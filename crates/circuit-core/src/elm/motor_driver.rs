// SPDX-License-Identifier: GPL-2.0-or-later
//! An L298N dual H-bridge motor driver module, for microcontroller sketches.
//!
//! CircuitJS1 has DC motors but nothing that drives one from logic pins, so
//! this is an addition, not a port. The module has two bridges, A (OUT1,
//! OUT2) and B (OUT3, OUT4). While a bridge's enable (ENA, ENB) is high,
//! each of its outputs follows its input (IN1..IN4): high connects it to the
//! motor supply (+12V), low to GND; while the enable is low, both float.
//!
//! Speed control means PWM on an enable pin — `analogWrite` at 490 Hz on the
//! Uno, a period about as long as a timestep, so neither the level at the
//! end of a step nor the share of one step says what the motor gets. The
//! inputs are read from the board's pin trace ([`crate::pin_trace`]) at the
//! firmware's cycle, and the share of time each output is driven high is
//! measured over its last whole PWM period (rising edge to rising edge);
//! with no edge for two periods it is the output's level again. For the next
//! step each output is its average: a conductance of `f / R_ON` to the
//! supply and `(1 − f) / R_ON` to GND, `f` being that share. That is a
//! source at `f × supply` behind `R_ON`, and the supply current flows in
//! through +12V as it should. The time an output floats counts as low (the
//! motor current carries on through the lower switch or diode, as in slow
//! decay); an output whose enable is steadily low floats. Not modelled: the switches' saturation drop (about 2 V on a
//! real L298 at 1 A), the module's 5 V regulator, current sensing and
//! thermal shutdown.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_trace::LogicInputs;
use crate::sim::State;

/// The L298N module's type code: next free after the joystick.
pub const L298N_DUMP_TYPE: i32 = 255;

const PITCH: i32 = 16;
/// Left edge, top to bottom.
const ENA: usize = 0;
const IN1: usize = 1;
const ENB: usize = 5;
const VS: usize = 6;
const GND: usize = 7;
/// Right edge: OUT1..OUT4, level with IN1..IN4.
const OUT1: usize = 8;
const POSTS: usize = 12;
const LABELS: [&str; POSTS] = [
    "ENA", "IN1", "IN2", "IN3", "IN4", "ENB", "+12V", "GND", "OUT1", "OUT2", "OUT3", "OUT4",
];
const BODY_X: i32 = 16;
const BODY_W: i32 = 128;
const BODY_TOP: i32 = -16;
const BODY_H: i32 = 144;

/// One switch of a bridge, on.
const R_ON: f64 = 1.0;
/// An output that is off, and an input's own leakage.
const R_OFF: f64 = 1e9;
const R_IN: f64 = 1e6;
/// The L298's input high threshold (`VIH` minimum 2.3 V).
const VIH: f64 = 2.3;

/// The inputs in the order [`LogicInputs`] sees them: IN1..IN4, ENA, ENB.
const INPUT_POSTS: [usize; 6] = [IN1, IN1 + 1, IN1 + 2, IN1 + 3, ENA, ENB];

/// The share of time a signal is high, measured over its last whole PWM
/// period: from one rising edge to the next, on the firmware's clock. A
/// signal with no period yet, or none for two periods, reads as its level;
/// a signal only seen as a voltage has no clock and also reads as its level.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct DutyMeter {
    high: bool,
    changed_at: Option<u64>,
    last_rise: Option<u64>,
    last_fall: Option<u64>,
    period: Option<u64>,
    duty: Option<f64>,
}

impl DutyMeter {
    fn set(&mut self, high: bool, at: Option<u64>) {
        if high == self.high {
            return;
        }
        self.high = high;
        let Some(t) = at else {
            *self = DutyMeter {
                high,
                ..DutyMeter::default()
            };
            return;
        };
        if high {
            if let (Some(r0), Some(f)) = (self.last_rise, self.last_fall) {
                if r0 < f && f <= t && r0 < t {
                    self.period = Some(t - r0);
                    self.duty = Some((f - r0) as f64 / (t - r0) as f64);
                }
            }
            self.last_rise = Some(t);
        } else {
            self.last_fall = Some(t);
        }
        self.changed_at = Some(t);
    }

    /// The share of time high as of cycle `now`.
    fn value(&self, now: Option<u64>) -> f64 {
        match (self.duty, self.period, self.changed_at, now) {
            (Some(d), Some(p), Some(c), Some(n)) if n.saturating_sub(c) <= 2 * p => d,
            _ => f64::from(u8::from(self.high)),
        }
    }
}

pub struct L298nElm {
    base: Base,
    input: LogicInputs,
    /// Each input's level (IN1..IN4, ENA, ENB), as last replayed.
    levels: [bool; 6],
    /// Each output driven high (its enable and its input both high), and
    /// each bridge's enable.
    out_high: [DutyMeter; 4],
    enabled: [DutyMeter; 2],
    /// Each output's conductance to the supply and to GND this step.
    g_up: [f64; 4],
    g_down: [f64; 4],
    /// Each output's share of the step driven high, and whether it was
    /// driven at all, for the info panel and drawing.
    duty: [f64; 4],
    driven: [bool; 4],
}

impl L298nElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = L298nElm {
            base: Base::at(x, y),
            input: LogicInputs::new(6),
            levels: [false; 6],
            out_high: [DutyMeter::default(); 4],
            enabled: [DutyMeter::default(); 2],
            g_up: [1.0 / R_OFF; 4],
            g_down: [1.0 / R_OFF; 4],
            duty: [0.0; 4],
            driven: [false; 4],
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Option<Self> {
        let mut e = L298nElm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    fn post_point(&self, n: usize) -> Point {
        if n < OUT1 {
            Point {
                x: self.base.x,
                y: self.base.y + n as i32 * PITCH,
            }
        } else {
            Point {
                x: self.base.x + BODY_X + BODY_W + BODY_X,
                y: self.base.y + (n - OUT1 + 1) as i32 * PITCH,
            }
        }
    }

    /// Whether output `k` (0..4) is enabled and high, from the input levels.
    fn output_state(levels: &[bool; 6], k: usize) -> Option<bool> {
        let enable = if k < 2 { levels[4] } else { levels[5] };
        enable.then_some(levels[k])
    }

    /// Input `input` changed to `high` at `cycle`: move the meters along.
    fn input_changed(&mut self, input: usize, high: bool, cycle: Option<u64>) {
        self.levels[input] = high;
        for k in 0..4 {
            let now = Self::output_state(&self.levels, k) == Some(true);
            self.out_high[k].set(now, cycle);
        }
        for b in 0..2 {
            self.enabled[b].set(self.levels[4 + b], cycle);
        }
    }

    /// Set the outputs for the next step from the meters as of cycle `now`.
    fn apply(&mut self, now: Option<u64>) {
        for k in 0..4 {
            let driven = self.enabled[k / 2].value(now) > 0.0;
            let duty = if driven {
                self.out_high[k].value(now)
            } else {
                0.0
            };
            self.duty[k] = duty;
            self.driven[k] = driven;
            if driven {
                self.g_up[k] = (duty / R_ON).max(1.0 / R_OFF);
                self.g_down[k] = ((1.0 - duty) / R_ON).max(1.0 / R_OFF);
            } else {
                self.g_up[k] = 1.0 / R_OFF;
                self.g_down[k] = 1.0 / R_OFF;
            }
        }
    }

    /// What bridge `b` (0 for A, 1 for B) puts across its motor, as a share
    /// of the supply: positive when OUT1 (OUT3) is the high side.
    pub fn bridge_drive(&self, b: usize) -> Option<f64> {
        let (p, q) = (2 * b, 2 * b + 1);
        (self.driven[p] || self.driven[q]).then(|| self.duty[p] - self.duty[q])
    }

    fn bridge_text(&self, b: usize) -> String {
        let name = if b == 0 { "A" } else { "B" };
        match self.bridge_drive(b) {
            None => format!("{name}: off"),
            Some(d) if d.abs() < 1e-9 => format!("{name}: brake"),
            Some(d) => format!(
                "{name}: {} {:.0}%",
                if d > 0.0 { "forward" } else { "reverse" },
                d.abs() * 100.0
            ),
        }
    }
}

impl Elm for L298nElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::L298n
    }
    fn dump_type(&self) -> i32 {
        L298N_DUMP_TYPE
    }
    fn dump(&self) -> String {
        self.dump_base()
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
        self.base.point2 = self.post_point(GND);
        self.base.x2 = x + BODY_X + BODY_W + BODY_X;
        self.base.y2 = y + GND as i32 * PITCH;
        self.set_bbox(
            x,
            y + BODY_TOP,
            x + BODY_X + BODY_W + BODY_X,
            y + BODY_TOP + BODY_H,
        );
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        // The outputs, the supply and GND are joined through the switches;
        // the inputs are only leakage to GND.
        let power = |n: usize| n >= VS;
        power(n1) && power(n2)
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        for &p in &INPUT_POSTS {
            st.stamp_resistor(n[p], n[GND], R_IN);
        }
        // The switches change between steps, so they go in each step.
        for p in [VS, GND, OUT1, OUT1 + 1, OUT1 + 2, OUT1 + 3] {
            st.stamp_non_linear(n[p]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        for k in 0..4 {
            st.stamp_conductance(n[VS], n[OUT1 + k], self.g_up[k]);
            st.stamp_conductance(n[OUT1 + k], n[GND], self.g_down[k]);
        }
    }

    fn start_iteration(&mut self, st: &mut State) {
        let nodes: Vec<_> = INPUT_POSTS.iter().map(|&p| self.base.nodes[p]).collect();
        LogicInputs::watch(&mut st.pin_traces, &nodes);
    }

    fn step_finished(&mut self, st: &mut State) {
        let gnd = self.base.volts[GND];
        let nodes: Vec<_> = INPUT_POSTS.iter().map(|&p| self.base.nodes[p]).collect();
        let volts: Vec<f64> = INPUT_POSTS
            .iter()
            .map(|&p| self.base.volts[p] - gnd)
            .collect();
        let edges = self.input.step(&mut st.pin_traces, &nodes, &volts, VIH);
        for e in edges {
            self.input_changed(e.input, e.high, e.cycle);
        }
        self.apply(self.input.reached());
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let v = &self.base.volts;
        let up = |k: usize| (v[VS] - v[OUT1 + k]) * self.g_up[k];
        let down = |k: usize| (v[OUT1 + k] - v[GND]) * self.g_down[k];
        let leak = |p: usize| (v[p] - v[GND]) / R_IN;
        match n {
            VS => -(0..4).map(up).sum::<f64>(),
            GND => {
                (0..4).map(down).sum::<f64>() + INPUT_POSTS.iter().map(|&p| leak(p)).sum::<f64>()
            }
            p if p >= OUT1 => {
                let k = p - OUT1;
                up(k) - down(k)
            }
            p => -leak(p),
        }
    }

    fn reset(&mut self) {
        let fresh = L298nElm::new(0, 0);
        self.input = fresh.input;
        self.levels = fresh.levels;
        self.out_high = fresh.out_high;
        self.enabled = fresh.enabled;
        self.g_up = fresh.g_up;
        self.g_down = fresh.g_down;
        self.duty = fresh.duty;
        self.driven = fresh.driven;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "L298N motor driver".to_string();
        arr[1] = self.bridge_text(0);
        arr[2] = self.bridge_text(1);
        arr[3] = format!(
            "supply = {}",
            crate::units::get_voltage_text(self.base.volts[VS] - self.base.volts[GND])
        );
    }

    fn edit_info(&self, _n: usize) -> Option<EditInfo> {
        None
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        for n in 0..POSTS {
            let p = self.post_point(n);
            let edge_x = if n < OUT1 {
                x + BODY_X
            } else {
                x + BODY_X + BODY_W
            };
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: edge_x, y: p.y });
        }
        d.set_color(&Color::rgb(170, 30, 30));
        d.fill_rect(x + BODY_X, y + BODY_TOP, BODY_W, BODY_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + BODY_X, y + BODY_TOP, BODY_W, BODY_H);
        // The heatsink.
        d.set_color(&Color::rgb(40, 40, 40));
        d.fill_rect(x + BODY_X + 44, y + BODY_TOP + 6, 40, 24);
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in LABELS.iter().enumerate() {
            let p = self.post_point(n);
            if n < OUT1 {
                d.draw_string(label, x + BODY_X + 3, p.y + 3);
            } else {
                d.draw_string(label, x + BODY_X + BODY_W - 26, p.y + 3);
            }
            crate::elm::draw_post(d, p, &white);
        }
        d.draw_string("L298N", x + BODY_X + 48, y + BODY_TOP + 44);
        d.draw_string(&self.bridge_text(0), x + BODY_X + 40, y + 5 * PITCH + 3);
        d.draw_string(&self.bridge_text(1), x + BODY_X + 40, y + 6 * PITCH + 3);
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[L298N_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["L298nElm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        L298N_DUMP_TYPE => Some(ElmKind::L298n),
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
        "L298nElm" => Some(Box::new(L298nElm::new(x1, y1))),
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
        L298N_DUMP_TYPE => Some(Box::new(L298nElm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IN_1: usize = 0;
    const IN_2: usize = 1;
    const EN_A: usize = 4;

    fn levels(in1: bool, in2: bool, ena: bool) -> [bool; 6] {
        [in1, in2, false, false, ena, false]
    }

    #[test]
    fn an_enabled_output_follows_its_input_and_a_disabled_one_floats() {
        assert_eq!(
            L298nElm::output_state(&levels(true, false, true), 0),
            Some(true)
        );
        assert_eq!(
            L298nElm::output_state(&levels(true, false, true), 1),
            Some(false)
        );
        assert_eq!(L298nElm::output_state(&levels(true, false, false), 0), None);
        assert_eq!(
            L298nElm::output_state(&levels(true, false, true), 2),
            None,
            "ENB low"
        );
    }

    #[test]
    fn the_duty_is_measured_over_a_whole_period() {
        let mut m = DutyMeter::default();
        m.set(true, Some(1000));
        assert_eq!(m.value(Some(1500)), 1.0, "no period yet: the level");
        m.set(false, Some(1750));
        m.set(true, Some(2000));
        assert_eq!(m.value(Some(2100)), 0.75);
        m.set(false, Some(2250)); // the next period is shorter on time
        assert_eq!(m.value(Some(2300)), 0.75, "still the last whole period");
        m.set(true, Some(3000));
        assert_eq!(m.value(Some(3100)), 0.25);
        // Two periods with no edge: steady at the level again.
        assert_eq!(m.value(Some(3000 + 2 * 1000 + 1)), 1.0);
        // An edge seen only as a voltage has no clock.
        m.set(false, None);
        assert_eq!(m.value(Some(5000)), 0.0);
    }

    #[test]
    fn pwm_on_the_enable_averages_to_its_duty() {
        let mut e = L298nElm::new(0, 0);
        e.input_changed(IN_1, true, Some(0));
        // ENA at 75 %, period 1000 cycles.
        for p in 0..3u64 {
            e.input_changed(EN_A, true, Some(1000 * p + 10));
            e.input_changed(EN_A, false, Some(1000 * p + 760));
        }
        e.input_changed(EN_A, true, Some(3010));
        e.apply(Some(3200));
        assert!((e.duty[0] - 0.75).abs() < 1e-12, "{}", e.duty[0]);
        assert_eq!(e.duty[1], 0.0);
        assert_eq!(e.bridge_drive(0), Some(0.75));
        assert_eq!(e.bridge_drive(1), None, "bridge B never enabled");
        // OUT1: 0.75 S up, 0.25 S down, a 0.75 × supply source behind 1 Ω.
        assert!((e.g_up[0] - 0.75).abs() < 1e-12);
        assert!((e.g_down[0] - 0.25).abs() < 1e-12);
        assert_eq!(e.bridge_text(0), "A: forward 75%");
    }

    #[test]
    fn both_inputs_equal_brake_the_motor() {
        let mut e = L298nElm::new(0, 0);
        e.input_changed(EN_A, true, None);
        e.input_changed(IN_1, true, None);
        e.input_changed(IN_2, true, None);
        e.apply(None);
        assert_eq!(e.bridge_drive(0), Some(0.0));
        assert_eq!(e.bridge_text(0), "A: brake");
        e.input_changed(IN_1, false, None);
        e.apply(None);
        assert_eq!(e.bridge_text(0), "A: reverse 100%");
        e.input_changed(EN_A, false, None);
        e.apply(None);
        assert_eq!(e.bridge_text(0), "A: off");
    }
}

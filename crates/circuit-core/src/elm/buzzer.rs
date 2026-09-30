// SPDX-License-Identifier: GPL-2.0-or-later
//! A buzzer for microcontroller sketches, passive or active.
//!
//! CircuitJS1 has an audio output element but nothing that shows the pitch a
//! sketch plays, so this is an addition modelled on Wokwi's buzzer, not a
//! port. `tone()` on the Uno toggles its pin from Timer2's compare interrupt,
//! hundreds of times inside one timestep, which no step-end voltage can
//! follow; the buzzer replays the board's pin trace ([`crate::pin_trace`])
//! and times the edges on the firmware's clock, falling back to voltages on
//! the simulation's clock when no board drives it.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_trace::LogicInputs;
use crate::sim::State;

/// The buzzer's type code.
pub const BUZZER_DUMP_TYPE: i32 = 238;

/// The rising edges a frequency is worked out over, at most.
const EDGES: usize = 16;
/// A tone whose next rising edge is this late (in periods) has stopped.
const SILENT_AFTER_PERIODS: f64 = 3.0;
/// And never later than this, however low the tone.
const SILENT_AFTER: f64 = 0.1;

/// The pitch of a square wave, from the times of its rising edges.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PitchMeter {
    /// Recent rising edges, oldest first, in seconds on one clock.
    rises: Vec<f64>,
}

impl PitchMeter {
    /// A rising edge at `t`. An edge on a clock that went backwards (a
    /// different clock, or a reset) starts over.
    pub fn rise(&mut self, t: f64) {
        if self.rises.last().is_some_and(|&last| t <= last) {
            self.rises.clear();
        }
        self.rises.push(t);
        if self.rises.len() > EDGES {
            self.rises.remove(0);
        }
    }

    /// The frequency at `now`: the mean period over the edges kept, or
    /// `None` when there are fewer than two or the last one is too old.
    pub fn frequency(&self, now: f64) -> Option<f64> {
        let (&first, &last) = (self.rises.first()?, self.rises.last()?);
        let n = self.rises.len();
        if n < 2 || last <= first {
            return None;
        }
        let period = (last - first) / (n - 1) as f64;
        let late = (SILENT_AFTER_PERIODS * period).min(SILENT_AFTER);
        (now - last <= late).then_some(1.0 / period)
    }

    pub fn clear(&mut self) {
        self.rises.clear();
    }
}

const POSTS: usize = 2;
const PLUS: usize = 0;
const MINUS: usize = 1;
const LABELS: [&str; POSTS] = ["+", "−"];
const PITCH: i32 = 16;
const BODY_X: i32 = 16;
const BODY: i32 = 48;
/// A magnetic transducer's coil (42 Ω is a common value) for the passive
/// buzzer; an active one's oscillator draws about 25 mA at 5 V.
const R_PASSIVE: f64 = 42.0;
const R_ACTIVE: f64 = 200.0;
/// An active buzzer sounds above this; anything counts as an edge above
/// half of it.
const ACTIVE_MIN_V: f64 = 2.5;

/// A buzzer on + and −: passive (it sounds the frequency it is driven at)
/// or active (it sounds its own tone while + is high).
pub struct BuzzerElm {
    base: Base,
    active: bool,
    input: LogicInputs,
    meter: PitchMeter,
    /// Where the last measurement stands: a clock reading on the edges'
    /// own clock, so a frequency can go stale.
    now: f64,
    /// The level on + as last seen.
    high: bool,
}

impl BuzzerElm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, false)
    }

    fn with(x: i32, y: i32, active: bool) -> Self {
        let mut e = BuzzerElm {
            base: Base::at(x, y),
            active,
            input: LogicInputs::new(1),
            meter: PitchMeter::default(),
            now: 0.0,
            high: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let active = toks.next_i32().unwrap_or(0) != 0;
        let mut e = BuzzerElm::with(x1, y1, active);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    /// The pitch a passive buzzer is sounding, in hertz.
    pub fn frequency(&self) -> Option<f64> {
        self.meter.frequency(self.now)
    }

    /// Whether it makes a sound at all.
    pub fn sounding(&self) -> bool {
        if self.active {
            self.high
        } else {
            self.frequency().is_some()
        }
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }

    fn status(&self) -> String {
        match (self.active, self.frequency()) {
            (true, _) if self.high => "sounding".to_string(),
            (true, _) => "silent".to_string(),
            (false, Some(f)) => format!("{f:.1} Hz"),
            (false, None) => "silent".to_string(),
        }
    }
}

impl Elm for BuzzerElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Buzzer
    }
    fn dump_type(&self) -> i32 {
        BUZZER_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), u8::from(self.active))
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
        self.base.x2 = x + BODY_X + BODY;
        self.base.y2 = y + PITCH;
        self.set_bbox(x, y - 16, x + BODY_X + BODY, y + 32);
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        true
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let r = if self.active { R_ACTIVE } else { R_PASSIVE };
        let i = (self.base.volts[PLUS] - self.base.volts[MINUS]) / r;
        if n == PLUS {
            -i
        } else {
            i
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let r = if self.active { R_ACTIVE } else { R_PASSIVE };
        st.stamp_resistor(self.base.nodes[PLUS], self.base.nodes[MINUS], r);
    }

    fn start_iteration(&mut self, st: &mut State) {
        LogicInputs::watch(&mut st.pin_traces, &[self.base.nodes[PLUS]]);
    }

    fn step_finished(&mut self, st: &mut State) {
        let volts = [self.base.volts[PLUS] - self.base.volts[MINUS]];
        let edges = self.input.step(
            &mut st.pin_traces,
            &[self.base.nodes[PLUS]],
            &volts,
            ACTIVE_MIN_V,
        );
        let hz = self.input.hz();
        for e in edges {
            let t = match e.cycle {
                Some(c) if hz > 0 => c as f64 / hz as f64,
                _ => st.t,
            };
            if e.high && !self.high {
                self.meter.rise(t);
            }
            self.high = e.high;
            self.now = t;
        }
        // Where the clock the edges were timed on has got to: the end of
        // the replayed span, or the simulation's time.
        self.now = match self.input.reached() {
            Some(to) if hz > 0 => to as f64 / hz as f64,
            _ if hz == 0 => st.t,
            _ => self.now,
        };
    }

    fn reset(&mut self) {
        self.input = LogicInputs::new(1);
        self.meter.clear();
        self.now = 0.0;
        self.high = false;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = if self.active {
            "active buzzer".to_string()
        } else {
            "passive buzzer".to_string()
        };
        arr[1] = self.status();
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        (n == 0).then(|| {
            EditInfo::choice(
                "Type",
                vec!["Passive".into(), "Active".into()],
                i32::from(self.active),
            )
        })
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 {
            self.active = ei.selected() == 1;
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let body_x = x + BODY_X;
        for n in 0..POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(
                d,
                p,
                Point {
                    x: body_x + 4,
                    y: p.y,
                },
            );
        }
        // The round black case with its sound hole, ringed while sounding.
        let (cx, cy) = (body_x + BODY / 2, y + PITCH / 2);
        if self.sounding() {
            d.set_color(&Color::rgb(255, 200, 60));
            d.fill_oval(cx - 26, cy - 26, 52, 52);
        }
        d.set_color(&Color::rgb(30, 30, 30));
        d.fill_oval(cx - 22, cy - 22, 44, 44);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.fill_oval(cx - 4, cy - 4, 8, 8);
        d.set_color(&Color::rgb(30, 30, 30));
        d.fill_oval(cx - 3, cy - 3, 6, 6);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, p.x + 4, p.y - 3);
            crate::elm::draw_post(d, p, &white);
        }
        d.set_font(9.0, false);
        let text = self.status();
        let w = ctx.measure(&text, 9.0, false) as i32;
        d.draw_string(&text, cx - w / 2, y + 40);
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[BUZZER_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["BuzzerElm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        BUZZER_DUMP_TYPE => Some(ElmKind::Buzzer),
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
        "BuzzerElm" => Some(Box::new(BuzzerElm::new(x1, y1))),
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
        BUZZER_DUMP_TYPE => Some(Box::new(BuzzerElm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    #[test]
    fn the_pitch_is_the_mean_period_of_the_last_rising_edges() {
        let mut m = PitchMeter::default();
        assert_eq!(m.frequency(0.0), None);
        // tone(440) on the Uno: Timer2 at /128 with OCR2A 141 toggles every
        // 128 * 142 = 18 176 cycles, a period of 36 352 cycles.
        let period = 36_352.0 / 16e6;
        for k in 0..20 {
            m.rise(1.0 + k as f64 * period);
        }
        let last = 1.0 + 19.0 * period;
        let f = m.frequency(last).expect("a tone");
        assert!((f - 16e6 / 36_352.0).abs() < 1e-6, "{f}");
        // Three periods later with no edge it has stopped.
        assert!(m.frequency(last + 2.9 * period).is_some());
        assert!(m.frequency(last + 3.1 * period).is_none());
        // A clock that runs backwards starts over.
        m.rise(0.5);
        assert_eq!(m.frequency(0.5), None);
    }

    #[test]
    fn the_buzzer_keeps_its_type_in_the_file() {
        let e = registry::construct_element("BuzzerElm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Buzzer);
        assert!(registry::is_ported(BUZZER_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(BUZZER_DUMP_TYPE),
            Some(ElmKind::Buzzer)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Buzzer));
        assert!(is_a(ElmKind::Buzzer, ElmKind::CircuitElm));
        assert_eq!(e.dump(), "238 0 0 64 16 0 0");
        let mut e = BuzzerElm::new(0, 0);
        let mut st = State::default();
        let mut ei = e.edit_info(0).unwrap();
        ei.widget = crate::elm::EditWidget::Choice(vec![], 1);
        e.set_edit_value(0, &ei, &mut st);
        assert_eq!(e.dump(), "238 0 0 64 16 0 1");
        let mut toks = Tokens::new("1");
        let e = BuzzerElm::undump(0, 0, 64, 16, 0, &mut toks).unwrap();
        assert!(e.active);
    }
}

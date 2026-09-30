// SPDX-License-Identifier: GPL-2.0-or-later
//! The analog sensor modules that fill Arduino kits — MQ-2 gas, soil
//! moisture, rain, flame, sound, photoresistor — which all share one board:
//! the sensor, an LM393 comparator against a trimmer, and four pins.
//!
//! CircuitJS1 has none of these boards; this is an addition. AO carries the
//! reading as a share of the supply, through the module's divider (modelled
//! as 10 kΩ of source resistance). DO is the comparator's open-collector
//! output with the module's 10 kΩ pull-up: it goes low while the reading is
//! above the threshold set in the dialog (the trimmer), and high otherwise,
//! as on most of these boards; the dialog can turn that round for the ones
//! wired the other way. The reading is set in the dialog; pressing on the
//! sensor stands for a strong stimulus (a flame, a puff of gas, a wet
//! finger) and holds it at 100 % until released.
//!
//! What the reading means is the module's own business: the kinds differ
//! only in name and picture. Not modelled: the sensors' response times and
//! warm-up (an MQ-2 wants minutes), the comparator's hysteresis, noise.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::sim::State;

/// Next free after the DS1307.
pub const SENSOR_MODULE_DUMP_TYPE: i32 = 258;

const PITCH: i32 = 16;
const VCC: usize = 0;
const GND: usize = 1;
const DO: usize = 2;
const AO: usize = 3;
const POSTS: usize = 4;
const LABELS: [&str; POSTS] = ["VCC", "GND", "DO", "AO"];
const BODY_X: i32 = 16;
const BODY_W: i32 = 112;
const BODY_TOP: i32 = -16;
const BODY_H: i32 = 80;
const HEAD_R: i32 = 18;

/// AO's source resistance, DO's pull-up, and the comparator's output
/// transistor when on.
const R_AO: f64 = 10_000.0;
const R_PULLUP: f64 = 10_000.0;
const R_DO_ON: f64 = 100.0;
const R_OFF: f64 = 1e9;

/// What the module is, for its name and picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorKind {
    Gas,
    SoilMoisture,
    Rain,
    Flame,
    Sound,
    Light,
}

const KINDS: [SensorKind; 6] = [
    SensorKind::Gas,
    SensorKind::SoilMoisture,
    SensorKind::Rain,
    SensorKind::Flame,
    SensorKind::Sound,
    SensorKind::Light,
];

impl SensorKind {
    fn name(self) -> &'static str {
        match self {
            SensorKind::Gas => "MQ-2 gas",
            SensorKind::SoilMoisture => "Soil moisture",
            SensorKind::Rain => "Rain",
            SensorKind::Flame => "Flame",
            SensorKind::Sound => "Sound",
            SensorKind::Light => "Light (LDR)",
        }
    }

    fn head_colour(self) -> Color {
        match self {
            SensorKind::Gas => Color::rgb(170, 170, 175),
            SensorKind::SoilMoisture => Color::rgb(200, 170, 80),
            SensorKind::Rain => Color::rgb(90, 140, 200),
            SensorKind::Flame => Color::rgb(40, 40, 50),
            SensorKind::Sound => Color::rgb(60, 60, 60),
            SensorKind::Light => Color::rgb(220, 120, 90),
        }
    }

    fn index(self) -> usize {
        KINDS.iter().position(|&k| k == self).unwrap_or(0)
    }
}

pub struct SensorModuleElm {
    base: Base,
    kind: SensorKind,
    /// The reading, 0..1.
    level: f64,
    /// The trimmer: DO switches when the reading passes this.
    threshold: f64,
    /// DO goes low above the threshold (the usual wiring), or high.
    low_when_above: bool,
    pressed: bool,
}

impl SensorModuleElm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, SensorKind::Gas, 0.2, 0.5, true)
    }

    fn with(
        x: i32,
        y: i32,
        kind: SensorKind,
        level: f64,
        threshold: f64,
        low_when_above: bool,
    ) -> Self {
        let mut e = SensorModuleElm {
            base: Base::at(x, y),
            kind,
            level,
            threshold,
            low_when_above,
            pressed: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let kind = toks
            .next_i32()
            .and_then(|k| KINDS.get(k as usize).copied())
            .unwrap_or(SensorKind::Gas);
        let unit =
            |v: Option<f64>, d: f64| v.filter(|v| v.is_finite()).unwrap_or(d).clamp(0.0, 1.0);
        let level = unit(toks.next_f64(), 0.2);
        let threshold = unit(toks.next_f64(), 0.5);
        let low_when_above = toks.next_i32().unwrap_or(1) != 0;
        let mut e = SensorModuleElm::with(x1, y1, kind, level, threshold, low_when_above);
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

    fn head(&self) -> Point {
        Point {
            x: self.base.x + BODY_X + BODY_W - HEAD_R - 8,
            y: self.base.y + BODY_TOP + BODY_H / 2,
        }
    }

    /// The reading the board sees now.
    pub fn reading(&self) -> f64 {
        if self.pressed {
            1.0
        } else {
            self.level
        }
    }

    /// Whether the comparator's output transistor is on: DO pulled low.
    fn do_low(&self) -> bool {
        (self.reading() > self.threshold) == self.low_when_above
    }

    fn conductances(&self) -> (f64, f64, f64) {
        let f = self.reading();
        let g_up = (f / R_AO).max(1.0 / R_OFF);
        let g_down = ((1.0 - f) / R_AO).max(1.0 / R_OFF);
        let g_do = if self.do_low() {
            1.0 / R_DO_ON
        } else {
            1.0 / R_OFF
        };
        (g_up, g_down, g_do)
    }
}

impl Elm for SensorModuleElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::SensorModule
    }
    fn dump_type(&self) -> i32 {
        SENSOR_MODULE_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.dump_base(),
            self.kind.index(),
            self.level,
            self.threshold,
            u8::from(self.low_when_above)
        )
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
        self.base.x2 = x + BODY_X + BODY_W;
        self.base.y2 = y + (POSTS as i32 - 1) * PITCH;
        self.set_bbox(x, y + BODY_TOP, x + BODY_X + BODY_W, y + BODY_TOP + BODY_H);
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        true
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[VCC], n[DO], R_PULLUP);
        for p in [VCC, GND, DO, AO] {
            st.stamp_non_linear(n[p]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        let (g_up, g_down, g_do) = self.conductances();
        st.stamp_conductance(n[VCC], n[AO], g_up);
        st.stamp_conductance(n[AO], n[GND], g_down);
        st.stamp_conductance(n[DO], n[GND], g_do);
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let v = &self.base.volts;
        let (g_up, g_down, g_do) = self.conductances();
        let up = (v[VCC] - v[AO]) * g_up;
        let down = (v[AO] - v[GND]) * g_down;
        let pull = (v[VCC] - v[DO]) / R_PULLUP;
        let sink = (v[DO] - v[GND]) * g_do;
        match n {
            VCC => -(up + pull),
            GND => down + sink,
            DO => pull - sink,
            _ => up - down,
        }
    }

    fn press_at(&mut self, x: i32, y: i32) -> bool {
        let c = self.head();
        let (dx, dy) = (x - c.x, y - c.y);
        if dx * dx + dy * dy > HEAD_R * HEAD_R {
            return false;
        }
        self.pressed = true;
        true
    }

    fn release_press(&mut self) {
        self.pressed = false;
    }

    fn reset(&mut self) {
        self.pressed = false;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = format!("{} sensor module", self.kind.name());
        arr[1] = format!("reading = {:.0}%", self.reading() * 100.0);
        arr[2] = format!("threshold = {:.0}%", self.threshold * 100.0);
        arr[3] = format!("DO {}", if self.do_low() { "low" } else { "high" });
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::choice(
                "Sensor",
                KINDS.iter().map(|k| k.name().to_string()).collect(),
                self.kind.index() as i32,
            )),
            1 => Some(EditInfo::text("Reading (%)", self.level * 100.0).with_dimensionless(true)),
            2 => Some(
                EditInfo::text("Threshold (%)", self.threshold * 100.0).with_dimensionless(true),
            ),
            3 => Some(EditInfo::choice(
                "DO above the threshold",
                vec!["Low (most modules)".into(), "High".into()],
                i32::from(!self.low_when_above),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        match n {
            0 => {
                if let Some(&k) = KINDS.get(ei.selected() as usize) {
                    self.kind = k;
                }
            }
            1 if ei.value.is_finite() => self.level = (ei.value / 100.0).clamp(0.0, 1.0),
            2 if ei.value.is_finite() => self.threshold = (ei.value / 100.0).clamp(0.0, 1.0),
            3 => self.low_when_above = ei.selected() == 0,
            _ => {}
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
        d.set_color(&Color::rgb(20, 70, 150));
        d.fill_rect(x + BODY_X, y + BODY_TOP, BODY_W, BODY_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + BODY_X, y + BODY_TOP, BODY_W, BODY_H);
        // The sensor head, and the DO LED lit while DO is low.
        let c = self.head();
        d.set_color(&self.kind.head_colour());
        d.fill_oval(c.x - HEAD_R, c.y - HEAD_R, 2 * HEAD_R, 2 * HEAD_R);
        let led = if self.do_low() {
            Color::rgb(80, 255, 80)
        } else {
            Color::rgb(30, 80, 30)
        };
        d.set_color(&led);
        d.fill_oval(x + BODY_X + 44, y + BODY_TOP + 6, 8, 8);
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, x + BODY_X + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
        // The kind along the bottom and the reading beside the LED, both
        // clear of the pin labels.
        d.draw_string(self.kind.name(), x + BODY_X + 40, y + BODY_TOP + BODY_H - 4);
        d.draw_string(
            &format!("{:.0}%", self.reading() * 100.0),
            x + BODY_X + 40,
            y + PITCH + 3,
        );
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[SENSOR_MODULE_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["SensorModuleElm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        SENSOR_MODULE_DUMP_TYPE => Some(ElmKind::SensorModule),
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
        "SensorModuleElm" => Some(Box::new(SensorModuleElm::new(x1, y1))),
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
        SENSOR_MODULE_DUMP_TYPE => {
            Some(Box::new(SensorModuleElm::undump(x1, y1, x2, y2, f, toks)?))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn do_goes_low_above_the_threshold_unless_turned_round() {
        let mut e = SensorModuleElm::new(0, 0);
        e.level = 0.3;
        assert!(!e.do_low());
        e.level = 0.7;
        assert!(e.do_low());
        e.low_when_above = false;
        assert!(!e.do_low());
        e.level = 0.3;
        assert!(e.do_low());
    }

    #[test]
    fn a_press_holds_the_reading_at_full_scale() {
        let mut e = SensorModuleElm::new(0, 0);
        let h = e.head();
        assert!(!e.press_at(0, 0), "a post is not the sensor");
        assert!(e.press_at(h.x, h.y));
        assert_eq!(e.reading(), 1.0);
        e.release_press();
        assert_eq!(e.reading(), 0.2);
    }

    #[test]
    fn the_settings_survive_a_save() {
        let mut e = SensorModuleElm::new(0, 0);
        e.kind = SensorKind::Flame;
        e.level = 0.65;
        e.threshold = 0.4;
        e.low_when_above = false;
        let dump = e.dump();
        assert_eq!(dump, "258 0 0 128 48 0 3 0.65 0.4 0");
        let mut toks = Tokens::new("3 0.65 0.4 0");
        let back = SensorModuleElm::undump(0, 0, 128, 48, 0, &mut toks).unwrap();
        assert_eq!(back.dump(), dump);
    }
}

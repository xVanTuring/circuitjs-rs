// SPDX-License-Identifier: GPL-2.0-or-later
//! Parts with several LEDs in one package: the RGB LED and the LED bar graph.
//!
//! CircuitJS1 has neither — its `LEDElm` is a single junction and
//! `LEDArrayElm` a logic-driven matrix — so, like [`crate::elm::display`],
//! these are additions for the Arduino line, modelled on the parts sold for
//! it rather than ported. Every channel is one [`Diode`] with the
//! `default-led` model, the junction `LEDElm` and `SevenSegElm` use, so a
//! channel draws exactly what a single LED would in the same place. Real green
//! and blue dies drop nearer 3 V than 2 V; one model for all colours is a
//! simplification, noted in `docs/DEVIATIONS.md`.
//!
//! What a single LED does not need is the brightness rule. `LEDElm` shows the
//! current of the last timestep, and a pin doing `analogWrite` spends each
//! frame flicking between full current and none, so a PWM-dimmed channel
//! would blink at random instead of glowing dimmer. Here each channel shows
//! its current averaged over the timesteps since the previous frame — what an
//! eye integrates in that time — and keeps showing it through frames with no
//! timesteps behind them, so a paused circuit does not go dark.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::semiconductor::Diode;
use crate::elm::{Base, EditInfo, Elm, ElmKind, Point};
use crate::models::{DiodeModel, ModelStore};
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

/// Next free codes after the displays (218, 219); Java stops at 216 here.
pub const RGB_LED_DUMP_TYPE: i32 = 220;
pub const LED_BAR_GRAPH_DUMP_TYPE: i32 = 221;

/// The diode model every channel uses.
const LED_MODEL: &str = "default-led";

/// The current a channel shows at full brightness: `LEDElm`'s default
/// `maxBrightnessCurrent`.
const FULL_CURRENT: f64 = 0.01;

/// Post spacing, one grid step of the default 16.
const PITCH: i32 = 16;

// ---------------------------------------------------------------------------
// One LED in a package
// ---------------------------------------------------------------------------

/// One junction between two of the part's posts, and the brightness it has
/// shown.
struct Channel {
    diode: Diode,
    anode: usize,
    cathode: usize,
    /// Forward current at the last solution, anode to cathode.
    current: f64,
    /// Current summed over the timesteps since the last frame.
    sum: f64,
    steps: u32,
    /// The average the last frame showed.
    shown: f64,
}

impl Channel {
    fn new(model: &DiodeModel, anode: usize, cathode: usize) -> Self {
        let mut diode = Diode::new();
        diode.setup(model);
        Channel {
            diode,
            anode,
            cathode,
            current: 0.0,
            sum: 0.0,
            steps: 0,
            shown: 0.0,
        }
    }

    fn voltage(&self, volts: &[f64]) -> f64 {
        volts[self.anode] - volts[self.cathode]
    }

    fn stamp(&mut self, nodes: &[i32], st: &mut State) {
        self.diode.stamp(nodes[self.anode], nodes[self.cathode], st);
    }

    fn do_step(&mut self, volts: &[f64], st: &mut State) {
        let v = self.voltage(volts);
        self.diode.do_step(v, st);
    }

    fn calculate_current(&mut self, volts: &[f64]) {
        self.current = self.diode.calculate_current(self.voltage(volts));
    }

    /// One accepted timestep's worth of light.
    fn sample(&mut self) {
        self.sum += self.current;
        self.steps += 1;
    }

    /// The average current since the last frame, or what that frame showed
    /// when no timestep has run since.
    fn average(&self) -> f64 {
        if self.steps > 0 {
            self.sum / self.steps as f64
        } else {
            self.shown
        }
    }

    /// Close the frame: its average becomes what is shown, and the next frame
    /// averages afresh.
    fn end_frame(&mut self) -> f64 {
        self.shown = self.average();
        self.sum = 0.0;
        self.steps = 0;
        self.shown
    }

    fn reset(&mut self) {
        self.diode.reset();
        self.current = 0.0;
        self.sum = 0.0;
        self.steps = 0;
        self.shown = 0.0;
    }

    /// Current into the part at `post` from this channel.
    fn current_into(&self, post: usize) -> f64 {
        if post == self.anode {
            -self.current
        } else if post == self.cathode {
            self.current
        } else {
            0.0
        }
    }
}

/// `LEDElm.draw`'s mapping from current to an 8-bit intensity: logarithmic,
/// full at [`FULL_CURRENT`], so a dimmed LED still reads as lit.
fn intensity(current: f64) -> f64 {
    let mut w = current / FULL_CURRENT;
    if w > 0.0 {
        w = 255.0 * (1.0 + 0.2 * w.ln());
    }
    w.clamp(0.0, 255.0)
}

/// A colour scaled by a channel's intensity, over a dark floor so an unlit
/// segment still shows where it is.
fn lit_color(rgb: (f64, f64, f64), current: f64) -> Color {
    const FLOOR: f64 = 40.0;
    let w = intensity(current);
    let channel = |c: f64| (FLOOR + (255.0 - FLOOR) * c * w / 255.0) as i32;
    Color::rgb(channel(rgb.0), channel(rgb.1), channel(rgb.2))
}

// ---------------------------------------------------------------------------
// RGB LED
// ---------------------------------------------------------------------------

/// Legs in the order of the common 5 mm part: red, the common pin (the long
/// leg), green, blue.
const RGB_POSTS: usize = 4;
const RGB_COM: usize = 1;
const RGB_CHANNEL_POSTS: [usize; 3] = [0, 2, 3];
const RGB_LABELS: [&str; RGB_POSTS] = ["R", "C", "G", "B"];
const RGB_NAMES: [&str; 3] = ["R", "G", "B"];

/// A red, a green and a blue LED sharing one leg, which is either all three
/// cathodes (common cathode: drive a colour high to light it) or all three
/// anodes (common anode: COM to the supply, pull a colour low).
pub struct RgbLedElm {
    base: Base,
    common_anode: bool,
    channels: [Channel; 3],
}

impl RgbLedElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore) -> Self {
        let model = models.diode_with_name(LED_MODEL);
        let mut e = RgbLedElm {
            base: Base::at(x, y),
            common_anode: false,
            channels: RGB_CHANNEL_POSTS.map(|p| Channel::new(&model, p, RGB_COM)),
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    #[allow(clippy::too_many_arguments)] // the usual undump list, plus models
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
    ) -> Option<Self> {
        let model = models.diode_with_name(LED_MODEL);
        let mut e = RgbLedElm {
            base: Base::at_points(x1, y1, x2, y2, f),
            common_anode: toks.next_i32().unwrap_or(0) != 0,
            channels: RGB_CHANNEL_POSTS.map(|p| Channel::new(&model, p, RGB_COM)),
        };
        e.base.no_diagonal = true;
        e.orient_channels();
        e.set_points();
        Some(e)
    }

    pub fn common_anode(&self) -> bool {
        self.common_anode
    }

    /// Point every junction the way the common pin says.
    fn orient_channels(&mut self) {
        for (ch, &pin) in self.channels.iter_mut().zip(RGB_CHANNEL_POSTS.iter()) {
            (ch.anode, ch.cathode) = if self.common_anode {
                (RGB_COM, pin)
            } else {
                (pin, RGB_COM)
            };
        }
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x + n as i32 * PITCH,
            y: self.base.y,
        }
    }
}

impl Elm for RgbLedElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::RgbLed
    }
    fn dump_type(&self) -> i32 {
        RGB_LED_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), i32::from(self.common_anode))
    }
    fn post_count(&self) -> usize {
        RGB_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(RGB_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        // Fixed geometry: four legs in a row, the package above them.
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(RGB_POSTS - 1);
        self.base.x2 = x + 3 * PITCH;
        self.base.y2 = y;
        self.set_bbox(x - 4, y - 60, x + 3 * PITCH + 4, y + 4);
    }

    fn stamp(&mut self, st: &mut State) {
        for ch in &mut self.channels {
            ch.stamp(&self.base.nodes, st);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        for ch in &mut self.channels {
            ch.do_step(&self.base.volts, st);
        }
    }

    fn calculate_current(&mut self, _st: &mut State) {
        for ch in &mut self.channels {
            ch.calculate_current(&self.base.volts);
        }
    }

    fn step_finished(&mut self, _st: &mut State) {
        for ch in &mut self.channels {
            ch.sample();
        }
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        self.channels.iter().map(|ch| ch.current_into(n)).sum()
    }

    fn reset(&mut self) {
        for ch in &mut self.channels {
            ch.reset();
        }
        self.base.volts.fill(0.0);
        self.base.curcount = 0.0;
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = format!(
            "RGB LED (common {})",
            if self.common_anode {
                "anode"
            } else {
                "cathode"
            }
        );
        for (i, ch) in self.channels.iter().enumerate() {
            arr[1 + i] = format!(
                "{} = {}",
                RGB_NAMES[i],
                units::get_current_text(ch.average())
            );
        }
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        (n == 0).then(|| {
            EditInfo::choice(
                "Common pin",
                vec!["Common cathode".into(), "Common anode".into()],
                i32::from(self.common_anode),
            )
        })
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 {
            self.common_anode = ei.selected() == 1;
            self.orient_channels();
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let shown: Vec<f64> = self.channels.iter_mut().map(Channel::end_frame).collect();

        // Legs, coloured by their voltage like any other lead.
        for n in 0..RGB_POSTS {
            let p = self.post_point(n);
            // The common leg is the long one.
            let top = if n == RGB_COM { y - 24 } else { y - 18 };
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            d.draw_line(p.x, p.y, p.x, top);
        }

        // The package: the three colours mixed as the eye mixes them.
        let mix = |i: usize| {
            let w = intensity(shown[i]);
            (40.0 + 215.0 * w / 255.0) as i32
        };
        let (cx, cy, r) = (x + 3 * PITCH / 2, y - 38, 16);
        d.set_color(&Color::rgb(mix(0), mix(1), mix(2)));
        d.fill_oval(cx - r, cy - r, 2 * r, 2 * r);
        d.fill_rect(cx - r, cy, 2 * r, 14);
        let outline = if hl {
            ctx.s.select_color.clone()
        } else {
            Color::GRAY
        };
        d.set_color(&outline);
        crate::elm::draw_thick_circle(d, cx as f64, cy as f64, r as f64);
        d.draw_line(cx - r, cy, cx - r, cy + 14);
        d.draw_line(cx + r, cy, cx + r, cy + 14);
        d.draw_line(cx - r - 2, cy + 14, cx + r + 2, cy + 14);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in RGB_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, p.x + 2, y - 6);
            crate::elm::draw_post(d, p, &white);
        }
    }
}

// ---------------------------------------------------------------------------
// LED bar graph
// ---------------------------------------------------------------------------

const SEGMENTS: usize = 10;

/// The colours the part is sold in. The last is the level-meter version:
/// green from segment 1, yellow at 7 and 8, red at 9 and 10.
const BAR_COLORS: [&str; 6] = [
    "red",
    "green",
    "yellow",
    "blue",
    "white",
    "green-yellow-red",
];
const BAR_GYR: usize = 5;

fn bar_rgb(color: usize, segment: usize) -> (f64, f64, f64) {
    const RED: (f64, f64, f64) = (1.0, 0.1, 0.1);
    const GREEN: (f64, f64, f64) = (0.1, 1.0, 0.2);
    const YELLOW: (f64, f64, f64) = (1.0, 0.9, 0.1);
    match color {
        1 => GREEN,
        2 => YELLOW,
        3 => (0.2, 0.4, 1.0),
        4 => (1.0, 1.0, 1.0),
        BAR_GYR => match segment {
            0..=5 => GREEN,
            6 | 7 => YELLOW,
            _ => RED,
        },
        _ => RED,
    }
}

/// Ten LEDs side by side, each with its own anode (A1..A10, left) and cathode
/// (C1..C10, right).
pub struct LedBarGraphElm {
    base: Base,
    color: usize,
    channels: Vec<Channel>,
}

impl LedBarGraphElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore) -> Self {
        let mut e = LedBarGraphElm {
            base: Base::at(x, y),
            color: 0,
            channels: Self::segments(models),
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    #[allow(clippy::too_many_arguments)] // the usual undump list, plus models
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
    ) -> Option<Self> {
        let color = toks
            .next_i32()
            .unwrap_or(0)
            .clamp(0, BAR_COLORS.len() as i32 - 1) as usize;
        let mut e = LedBarGraphElm {
            base: Base::at_points(x1, y1, x2, y2, f),
            color,
            channels: Self::segments(models),
        };
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    fn segments(models: &mut ModelStore) -> Vec<Channel> {
        let model = models.diode_with_name(LED_MODEL);
        (0..SEGMENTS)
            .map(|i| Channel::new(&model, i, SEGMENTS + i))
            .collect()
    }

    fn post_point(&self, n: usize) -> Point {
        let row = (n % SEGMENTS) as i32;
        let col = if n < SEGMENTS { 0 } else { 3 * PITCH };
        Point {
            x: self.base.x + col,
            y: self.base.y + row * PITCH,
        }
    }
}

impl Elm for LedBarGraphElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::LedBarGraph
    }
    fn dump_type(&self) -> i32 {
        LED_BAR_GRAPH_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.color)
    }
    fn post_count(&self) -> usize {
        2 * SEGMENTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(2 * SEGMENTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        let bottom = y + (SEGMENTS as i32 - 1) * PITCH;
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(2 * SEGMENTS - 1);
        self.base.x2 = x + 3 * PITCH;
        self.base.y2 = bottom;
        self.set_bbox(x, y - PITCH / 2, x + 3 * PITCH, bottom + PITCH / 2);
    }

    fn stamp(&mut self, st: &mut State) {
        for ch in &mut self.channels {
            ch.stamp(&self.base.nodes, st);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        for ch in &mut self.channels {
            ch.do_step(&self.base.volts, st);
        }
    }

    fn calculate_current(&mut self, _st: &mut State) {
        for ch in &mut self.channels {
            ch.calculate_current(&self.base.volts);
        }
    }

    fn step_finished(&mut self, _st: &mut State) {
        for ch in &mut self.channels {
            ch.sample();
        }
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        self.channels.iter().map(|ch| ch.current_into(n)).sum()
    }

    fn reset(&mut self) {
        for ch in &mut self.channels {
            ch.reset();
        }
        self.base.volts.fill(0.0);
        self.base.curcount = 0.0;
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = format!("LED bar graph ({})", BAR_COLORS[self.color]);
        // "Lit" is a tenth of full brightness, the point where the log
        // mapping has come up from dark to about half intensity.
        let lit: Vec<String> = self
            .channels
            .iter()
            .enumerate()
            .filter(|(_, ch)| ch.average() > FULL_CURRENT / 10.0)
            .map(|(i, _)| (i + 1).to_string())
            .collect();
        arr[1] = if lit.is_empty() {
            "lit: none".to_string()
        } else {
            format!("lit: {}", lit.join(" "))
        };
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        (n == 0).then(|| {
            EditInfo::choice(
                "Color",
                BAR_COLORS.iter().map(|s| s.to_string()).collect(),
                self.color as i32,
            )
        })
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 {
            self.color = ei.selected().clamp(0, BAR_COLORS.len() as i32 - 1) as usize;
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let shown: Vec<f64> = self.channels.iter_mut().map(Channel::end_frame).collect();

        // Leads from both header columns to the body.
        const BODY_X: i32 = 8;
        const BODY_W: i32 = 3 * PITCH - 2 * BODY_X;
        for n in 0..2 * SEGMENTS {
            let p = self.post_point(n);
            let inner = if n < SEGMENTS {
                p.x + BODY_X
            } else {
                p.x - BODY_X
            };
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            d.draw_line(p.x, p.y, inner, p.y);
        }

        let top = y - PITCH / 2;
        let height = SEGMENTS as i32 * PITCH;
        d.set_color(&Color::rgb(30, 30, 30));
        d.fill_rect(x + BODY_X, top, BODY_W, height);
        let outline = if hl {
            ctx.s.select_color.clone()
        } else {
            Color::GRAY
        };
        d.set_color(&outline);
        d.draw_rect(x + BODY_X, top, BODY_W, height);

        for (i, current) in shown.iter().enumerate() {
            d.set_color(&lit_color(bar_rgb(self.color, i), *current));
            d.fill_rect(x + BODY_X + 4, y + i as i32 * PITCH - 5, BODY_W - 8, 10);
        }

        let white = ctx.s.white_color.clone();
        for n in 0..2 * SEGMENTS {
            crate::elm::draw_post(d, self.post_point(n), &white);
        }
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[RGB_LED_DUMP_TYPE, LED_BAR_GRAPH_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["RgbLedElm", "LedBarGraphElm"];

/// Does this module build `tint`?
pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

/// Kind for a type code this module owns.
pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        RGB_LED_DUMP_TYPE => Some(ElmKind::RgbLed),
        LED_BAR_GRAPH_DUMP_TYPE => Some(ElmKind::LedBarGraph),
        _ => None,
    }
}

pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    match name {
        "RgbLedElm" => Some(Box::new(RgbLedElm::new(x1, y1, models))),
        "LedBarGraphElm" => Some(Box::new(LedBarGraphElm::new(x1, y1, models))),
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
    models: &mut ModelStore,
    _grid_size: i32,
) -> Option<Box<dyn Elm>> {
    match tint {
        RGB_LED_DUMP_TYPE => Some(Box::new(RgbLedElm::undump(
            x1, y1, x2, y2, f, toks, models,
        )?)),
        LED_BAR_GRAPH_DUMP_TYPE => Some(Box::new(LedBarGraphElm::undump(
            x1, y1, x2, y2, f, toks, models,
        )?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    #[test]
    fn both_parts_are_their_own_kinds_reached_by_menu_and_file() {
        for (class, tint, kind) in [
            ("RgbLedElm", RGB_LED_DUMP_TYPE, ElmKind::RgbLed),
            (
                "LedBarGraphElm",
                LED_BAR_GRAPH_DUMP_TYPE,
                ElmKind::LedBarGraph,
            ),
        ] {
            let e = registry::construct_element(class, 0, 0).expect("constructible");
            assert_eq!(e.kind(), kind);
            assert!(registry::is_ported(tint));
            assert_eq!(registry::kind_for_type(tint), Some(kind));
            assert!(ALL_KINDS.contains(&kind));
            // Several posts in a fixed layout, not a chip's pin array.
            assert!(is_a(kind, ElmKind::CircuitElm));
            assert!(!is_a(kind, ElmKind::ChipElm));
        }
        assert_eq!(OWNED_CLASSES, ["RgbLedElm", "LedBarGraphElm"]);
    }

    #[test]
    fn the_rgb_led_saves_its_common_pin_and_reloads_to_the_same_line() {
        let mut models = ModelStore::new();
        let mut e = RgbLedElm::new(32, 48, &mut models);
        assert_eq!(e.dump(), "220 32 48 80 48 0 0");
        assert_eq!(
            (e.post(1).x, e.post(1).y),
            (48, 48),
            "COM is the second leg"
        );

        e.set_edit_value(
            0,
            &EditInfo::choice("Common pin", vec![], 1),
            &mut State::default(),
        );
        assert!(e.common_anode());
        let line = e.dump();
        assert_eq!(line, "220 32 48 80 48 0 1");

        let mut toks = Tokens::new("1");
        let back = RgbLedElm::undump(32, 48, 80, 48, 0, &mut toks, &mut models).expect("reloads");
        assert_eq!(back.dump(), line);
        // Common anode turns every junction around the shared leg.
        assert!(back.channels.iter().all(|ch| ch.anode == RGB_COM));
    }

    #[test]
    fn a_trimmed_line_loads_as_the_common_cathode_part() {
        let mut toks = Tokens::new("");
        let e = RgbLedElm::undump(0, 0, 48, 0, 0, &mut toks, &mut ModelStore::new()).unwrap();
        assert!(!e.common_anode());
    }

    #[test]
    fn the_bar_graph_saves_its_colour_and_keeps_anodes_left_of_cathodes() {
        let mut models = ModelStore::new();
        let mut e = LedBarGraphElm::new(0, 0, &mut models);
        assert_eq!(e.dump(), "221 0 0 48 144 0 0");
        assert_eq!((e.post(9).x, e.post(9).y), (0, 144), "A10");
        assert_eq!((e.post(10).x, e.post(10).y), (48, 0), "C1");

        e.set_edit_value(
            0,
            &EditInfo::choice("Color", vec![], BAR_GYR as i32),
            &mut State::default(),
        );
        let line = e.dump();
        assert_eq!(line, "221 0 0 48 144 0 5");
        let mut toks = Tokens::new("5");
        let back = LedBarGraphElm::undump(0, 0, 48, 144, 0, &mut toks, &mut models).unwrap();
        assert_eq!(back.dump(), line);
        let mut info = vec![String::new(); crate::elm::INFO_LEN];
        back.get_info(&mut info);
        assert_eq!(info[0], "LED bar graph (green-yellow-red)");
        assert_eq!(info[1], "lit: none");

        // A colour index from a newer file that this build does not know
        // falls back to the nearest one rather than indexing past the table.
        let mut toks = Tokens::new("99");
        let odd = LedBarGraphElm::undump(0, 0, 48, 144, 0, &mut toks, &mut models).unwrap();
        assert_eq!(odd.dump(), "221 0 0 48 144 0 5");
    }

    #[test]
    fn a_frame_shows_the_average_and_keeps_it_until_new_timesteps_arrive() {
        let mut ch = Channel::new(&ModelStore::new().diode_with_name(LED_MODEL), 0, 1);
        for i in 0..4 {
            ch.current = if i % 2 == 0 { 0.012 } else { 0.0 };
            ch.sample();
        }
        assert!((ch.average() - 0.006).abs() < 1e-12);
        assert!((ch.end_frame() - 0.006).abs() < 1e-12);
        // No timesteps since: the frame shows the same average again.
        assert!((ch.end_frame() - 0.006).abs() < 1e-12);
        ch.current = 0.0;
        ch.sample();
        assert_eq!(ch.end_frame(), 0.0);
    }

    #[test]
    fn intensity_is_full_at_ten_milliamps_and_dark_at_none() {
        assert_eq!(intensity(0.0), 0.0);
        assert_eq!(intensity(-1e-3), 0.0);
        assert_eq!(intensity(FULL_CURRENT), 255.0);
        assert_eq!(intensity(0.05), 255.0);
        let quarter = intensity(FULL_CURRENT / 4.0);
        assert!(quarter > 150.0 && quarter < 200.0, "{quarter}");
    }
}

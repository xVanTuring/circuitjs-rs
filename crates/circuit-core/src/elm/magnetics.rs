// SPDX-License-Identifier: GPL-2.0-or-later
//! Magnetics, electromechanical parts and energy-storage devices: potentiometer,
//! transformers, transmission line, relay, DC motor, fuse, spark gap,
//! memristor. Port of the corresponding CircuitJS1 classes
//! (Copyright (C) Paul Falstad and Iain Sharp).
//!
//! The crystal sits with the other `CompositeElm` subclasses in
//! [`crate::elm::analog`], which owns the composite toolkit.
//!
//! Owned by the magnetics workstream. See [`crate::elm::analog`] for the
//! dispatch contract.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::passive::Inductor;
use crate::elm::{draw_thick_line, Elm, ElmKind};
use crate::geom::{distance, iabs, interp_point, interp_point2, interp_point_offset, isign, Point};
use crate::matrix::Matrix;
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

/// Dump type codes owned by this module, in the order `create_ce` lists them.
///
/// `TimeDelayRelayElm` (414) is deliberately absent: `digital.rs` ports it as a
/// real `ChipElm` subclass, which is what the Java class is, and the registry
/// gives the digital family first refusal. The duplicate that used to live here
/// was unreachable, so it was removed rather than kept in sync by hand.
///
/// `CrystalElm` (412) lives in `analog.rs` with the other composites — see the
/// note there.
pub const OWNED_TYPES: &[i32] = &[
    174,        // PotElm
    'T' as i32, // TransformerElm
    169,        // TappedTransformerElm
    406,        // CustomTransformerElm
    171,        // TransLineElm
    178,        // RelayElm
    415,        // DCMotorElm
    404,        // FuseElm
    187,        // SparkGapElm
    'm' as i32, // MemristorElm
];

pub const OWNED_CLASSES: &[&str] = &[
    "PotElm",
    "TransformerElm",
    "TappedTransformerElm",
    "CustomTransformerElm",
    "TransLineElm",
    "RelayElm",
    "DCMotorElm",
    "FuseElm",
    "SparkGapElm",
    "MemristorElm",
];

/// The `maxTimeStep` a freshly created transmission line uses for its default
/// delay. The original read `sim.maxTimeStep`, which is 5 µs until a `$`
/// options line says otherwise; the resolved value is applied by
/// [`TransLineElm::configure`] on the first stamp.
const DEFAULT_MAX_TIME_STEP: f64 = 5e-6;

/// `Scope.VAL_R`. Collides with `VAL_IC` in the original, which is harmless
/// because only the memristor offers it.
const VAL_R: i32 = 2;

/// Append an info line when it fits in the caller's buffer.
///
/// The Java original wrote `String[10]` without bounds checks; a relay with
/// many poles can overrun it, and a panic is not an acceptable port of that.
fn put(arr: &mut [String], i: usize, s: String) {
    if i < arr.len() {
        arr[i] = s;
    }
}

/// `CircuitElm.comparePair`.
fn compare_pair(n1: usize, n2: usize, a: usize, b: usize) -> bool {
    (n1 == a && n2 == b) || (n1 == b && n2 == a)
}

/// `CirSim.invertMatrix`: invert in place through the same Crout LU the solver
/// uses, so the custom transformer's coefficients match the original bit for
/// bit rather than merely to within round-off.
fn invert_matrix(a: &mut [f64], n: usize) {
    if n == 0 {
        return;
    }
    let mut m = Matrix::from_flat(n, a.to_vec());
    let mut ipvt = vec![0i32; n];
    if !m.lu_factor(&mut ipvt) {
        return;
    }
    let mut inva = vec![0.0; n * n];
    let mut b = vec![0.0; n];
    for i in 0..n {
        for x in b.iter_mut() {
            *x = 0.0;
        }
        b[i] = 1.0;
        m.lu_solve(&ipvt, &mut b);
        for j in 0..n {
            inva[j * n + i] = b[j];
        }
    }
    a.copy_from_slice(&inva);
}

/// Tokenise a custom-transformer description with `StringTokenizer(desc,
/// ",:+", true)`. The bundled `Tokens` deliberately skips delimiters, so this
/// needs its own splitter that returns them.
fn split_desc(desc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in desc.chars() {
        if c == ',' || c == ':' || c == '+' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            out.push(c.to_string());
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// =========================================================================
// PotElm
// =========================================================================

/// `PotElm.FLAG_SHOW_VALUES`.
pub const POT_FLAG_SHOW_VALUES: i32 = 1;

/// `PotElm` — a three-terminal potentiometer.
///
/// The third post is *derived* geometry, not a dumped position: it is placed
/// by [`PotElm::set_points`] from `position`, so moving the wiper moves the
/// wiper post and with it the node it lands on. A wire has to already be at
/// that coordinate for the two to connect, which is how the original behaves.
pub struct PotElm {
    pub base: crate::elm::Base,
    pub position: f64,
    pub max_resistance: f64,
    pub resistance1: f64,
    pub resistance2: f64,
    pub current1: f64,
    pub current2: f64,
    pub current3: f64,
    pub curcount1: f64,
    pub curcount2: f64,
    pub curcount3: f64,
    pub slider_text: String,
    pub post3: Point,
    pub corner2: Point,
    pub arrow_point: Point,
    pub midpoint: Point,
    pub arrow1: Point,
    pub arrow2: Point,
    /// Grid pitch, needed because `setPoints` snaps the body length to a whole
    /// number of grid squares. Supplied by [`create_ce`]; the original read
    /// `sim.gridSize`.
    pub grid_size: i32,
}

impl PotElm {
    pub fn new(x: i32, y: i32, grid_size: i32) -> Self {
        let mut base = crate::elm::Base::at(x, y);
        base.flags = POT_FLAG_SHOW_VALUES;
        PotElm {
            base,
            position: 0.5,
            max_resistance: 1000.0,
            resistance1: 0.0,
            resistance2: 0.0,
            current1: 0.0,
            current2: 0.0,
            current3: 0.0,
            curcount1: 0.0,
            curcount2: 0.0,
            curcount3: 0.0,
            slider_text: "Resistance".to_string(),
            post3: Point::new(0, 0),
            corner2: Point::new(0, 0),
            arrow_point: Point::new(0, 0),
            midpoint: Point::new(0, 0),
            arrow1: Point::new(0, 0),
            arrow2: Point::new(0, 0),
            grid_size,
        }
    }

    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        grid_size: i32,
    ) -> Option<Self> {
        let max_resistance = toks.next_f64()?;
        let position = toks.next_f64()?;
        let mut slider_text = toks.next()?;
        while let Some(t) = toks.next() {
            slider_text.push(' ');
            slider_text.push_str(&t);
        }
        let mut e = PotElm::new(x1, y1, grid_size);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.max_resistance = max_resistance;
        e.position = position;
        e.slider_text = slider_text;
        Some(e)
    }

    /// The slider's value, 0..100, as `Scrollbar.getValue()` would report it.
    /// `getSliderValue()` in the newer original is the same mapping.
    pub fn get_slider_value(&self) -> i32 {
        ((self.position - 0.005) / 0.0099).round() as i32
    }

    /// `PotElm.setSliderValue` — the slider widget is the only thing that
    /// called this, so the port exposes it directly on the element.
    pub fn set_slider_value(&mut self, v: i32) {
        self.set_position(v as f64 * 0.0099 + 0.005);
    }

    /// Set the wiper, clamping to the [0, 1] range the resistance split needs.
    pub fn set_position(&mut self, pos: f64) {
        self.position = pos.clamp(0.0, 1.0);
        self.set_points();
    }
}

impl Elm for PotElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Pot
    }
    fn dump_type(&self) -> i32 {
        174
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {}",
            self.dump_base(),
            self.max_resistance,
            self.position,
            self.slider_text
        )
    }

    fn post_count(&self) -> usize {
        3
    }

    fn post(&self, n: usize) -> Point {
        match n {
            0 => self.base.point1,
            1 => self.base.point2,
            _ => self.post3,
        }
    }

    fn set_points(&mut self) {
        self.base_set_points();
        let (dx, dy) = (self.base.dx, self.base.dy);
        let grid = self.grid_size.max(1);
        let mut offset = 0;
        if iabs(dx) > iabs(dy) {
            let my_len = 2 * grid * isign(dx) * ((iabs(dx) + 2 * grid - 1) / (2 * grid));
            let p1 = self.base.point1;
            self.base.point2.x = p1.x + my_len;
            offset = if dx < 0 { dy } else { -dy };
            self.base.point2.y = p1.y;
        } else {
            let my_len = 2 * grid * isign(dy) * ((iabs(dy) + 2 * grid - 1) / (2 * grid));
            if dy != 0 {
                let p1 = self.base.point1;
                self.base.point2.y = p1.y + my_len;
                offset = if dy > 0 { dx } else { -dx };
                self.base.point2.x = p1.x;
            }
        }
        if offset == 0 {
            offset = grid;
        }
        let point1 = self.base.point1;
        let point2 = self.base.point2;
        self.base.dn = distance(point1, point2);
        self.calc_leads(32);

        let body_len = 32.0;
        let soff = (self.position - 0.5) * body_len;
        let f = soff / self.base.dn + 0.5;
        self.post3 = interp_point_offset(point1, point2, 0.5, offset as f64);
        self.corner2 = interp_point_offset(point1, point2, f, offset as f64);
        self.arrow_point = interp_point_offset(point1, point2, f, 8.0 * isign(offset) as f64);
        self.midpoint = interp_point(point1, point2, f);
        let (a1, a2) = interp_point2(
            self.corner2,
            self.arrow_point,
            (offset.abs() as f64 - 8.0 - 8.0) / (offset.abs() as f64 - 8.0),
            8.0,
        );
        self.arrow1 = a1;
        self.arrow2 = a2;
    }

    fn reset(&mut self) {
        self.curcount1 = 0.0;
        self.curcount2 = 0.0;
        self.curcount3 = 0.0;
        let n = self.post_count() + self.internal_node_count();
        for i in 0..n.min(self.base.volts.len()) {
            self.base.volts[i] = 0.0;
        }
        self.base.curcount = 0.0;
    }

    fn stamp(&mut self, st: &mut State) {
        self.resistance1 = self.max_resistance * self.position;
        self.resistance2 = self.max_resistance * (1.0 - self.position);
        let (n0, n1, n2) = (self.base.nodes[0], self.base.nodes[1], self.base.nodes[2]);
        st.stamp_resistor(n0, n2, self.resistance1);
        st.stamp_resistor(n2, n1, self.resistance2);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        if self.resistance1 == 0.0 {
            return; // avoid NaN
        }
        let (v0, v1, v2) = (self.base.volts[0], self.base.volts[1], self.base.volts[2]);
        self.current1 = (v0 - v2) / self.resistance1;
        self.current2 = (v1 - v2) / self.resistance2;
        self.current3 = -self.current1 - self.current2;
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 0 {
            return -self.current1;
        }
        if n == 1 {
            return -self.current2;
        }
        -self.current3
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        put(arr, 0, "potentiometer".to_string());
        put(
            arr,
            1,
            format!("Vd = {}", units::get_voltage_dtext(self.get_voltage_diff())),
        );
        put(
            arr,
            2,
            format!(
                "R1 = {}",
                units::get_unit_text(self.resistance1, units::OHM_STRING)
            ),
        );
        put(
            arr,
            3,
            format!(
                "R2 = {}",
                units::get_unit_text(self.resistance2, units::OHM_STRING)
            ),
        );
        put(
            arr,
            4,
            format!("I1 = {}", units::get_current_dtext(self.current1)),
        );
        put(
            arr,
            5,
            format!("I2 = {}", units::get_current_dtext(self.current2)),
        );
    }

    fn get_scope_text(&self, _v: i32) -> String {
        format!(
            "pot, {}",
            units::get_unit_text(self.max_resistance, units::OHM_STRING)
        )
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let segments = 16;
        let mut ox = 0i32;
        let hs = if ctx.s.euro_resistors { 6 } else { 8 };
        let (v1, v2, v3) = (self.base.volts[0], self.base.volts[1], self.base.volts[2]);
        let (point1, point2, lead1, lead2) = (
            self.base.point1,
            self.base.point2,
            self.base.lead1,
            self.base.lead2,
        );
        self.set_bbox_pts(point1, point2, hs as f64);
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let segf = 1.0 / segments as f64;
        let divide = (segments as f64 * self.position) as i32;
        // `(int)(segments*position)` is 0 for a wiper at the low end; the
        // original divides by it in floating point, which yields v3 either way.
        let seg_v = |i: i32| -> f64 {
            let mut v = if divide == 0 {
                v3
            } else {
                v1 + (v3 - v1) * i as f64 / divide as f64
            };
            if i >= divide {
                v = v3 + (v2 - v3) * (i - divide) as f64 / (segments - divide) as f64;
            }
            v
        };
        if !ctx.s.euro_resistors {
            // draw zigzag
            for i in 0..segments {
                let nx = match i & 3 {
                    0 => 1,
                    2 => -1,
                    _ => 0,
                };
                let c = ctx.voltage_color(seg_v(i), hl);
                d.set_color(&c);
                let ps1 = interp_point_offset(lead1, lead2, i as f64 * segf, (hs * ox) as f64);
                let ps2 =
                    interp_point_offset(lead1, lead2, (i + 1) as f64 * segf, (hs * nx) as f64);
                draw_thick_line(d, ps1, ps2);
                ox = nx;
            }
        } else {
            // draw rectangle
            let c = ctx.voltage_color(v1, hl);
            d.set_color(&c);
            let (ps1, ps2) = interp_point2(lead1, lead2, 0.0, hs as f64);
            draw_thick_line(d, ps1, ps2);
            for i in 0..segments {
                let c = ctx.voltage_color(seg_v(i), hl);
                d.set_color(&c);
                let (ps1, ps2) = interp_point2(lead1, lead2, i as f64 * segf, hs as f64);
                let (ps3, ps4) = interp_point2(lead1, lead2, (i + 1) as f64 * segf, hs as f64);
                draw_thick_line(d, ps1, ps3);
                draw_thick_line(d, ps2, ps4);
            }
            let (ps1, ps2) = interp_point2(lead1, lead2, 1.0, hs as f64);
            draw_thick_line(d, ps1, ps2);
        }
        let c = ctx.voltage_color(v3, hl);
        d.set_color(&c);
        draw_thick_line(d, self.post3, self.corner2);
        draw_thick_line(d, self.corner2, self.arrow_point);
        draw_thick_line(d, self.arrow1, self.arrow_point);
        draw_thick_line(d, self.arrow2, self.arrow_point);

        self.curcount1 = crate::elm::dot_count_add(self.current1, self.curcount1, ctx.s);
        self.curcount2 = crate::elm::dot_count_add(self.current2, self.curcount2, ctx.s);
        self.curcount3 = crate::elm::dot_count_add(self.current3, self.curcount3, ctx.s);
        let (c1, c2, c3) = (self.curcount1, self.curcount2, self.curcount3);
        if !ctx.is_dragging() {
            self.draw_dots_range(d, ctx, point1, self.midpoint, c1);
            self.draw_dots_range(d, ctx, point2, self.midpoint, c2);
            self.draw_dots_range(d, ctx, self.post3, self.corner2, c3);
            self.draw_dots_range(
                d,
                ctx,
                self.corner2,
                self.midpoint,
                c3 + distance(self.post3, self.corner2),
            );
        }
        self.draw_posts(d, ctx);

        if ctx.s.show_values
            && self.resistance1 > 0.0
            && (self.base.flags & POT_FLAG_SHOW_VALUES) != 0
        {
            let reverse_y = self.post3.x < lead1.x && lead1.x == lead2.x;
            let reverse_x = self.post3.y < lead1.y && lead1.x != lead2.x;
            let rev = (lead1.x == lead2.x && lead1.y < lead2.y)
                || (lead1.y == lead2.y && lead1.x > lead2.x);
            let (r1, r2) = if rev {
                (self.resistance2, self.resistance1)
            } else {
                (self.resistance1, self.resistance2)
            };
            let s1 = units::get_short_unit_text(r1, "");
            let s2 = units::get_short_unit_text(r2, "");
            let (size, bold) = ctx.s.units_font;
            d.set_font(size, bold);
            let white = ctx.s.white_color.clone();
            d.set_color(&white);
            let ya = (size / 2.0) as i32;
            let w = ctx.measure(&s1, size, bold) as i32;
            if lead1.x == lead2.x {
                let x = if !reverse_y {
                    self.arrow_point.x + 2
                } else {
                    self.arrow_point.x - 2 - w
                };
                d.draw_string(&s1, x, self.arrow1.y.max(self.arrow2.y) + 5 + ya);
            } else {
                let x = self.arrow1.x.min(self.arrow2.x) - 2 - w;
                let y = if !reverse_x {
                    self.arrow_point.y + 4 + ya
                } else {
                    self.arrow_point.y - 4
                };
                d.draw_string(&s1, x, y);
            }
            let w = ctx.measure(&s2, size, bold) as i32;
            if lead1.x == lead2.x {
                let x = if !reverse_y {
                    self.arrow_point.x + 2
                } else {
                    self.arrow_point.x - 2 - w
                };
                d.draw_string(&s2, x, self.arrow1.y.min(self.arrow2.y) - 3);
            } else {
                let x = self.arrow1.x.max(self.arrow2.x) + 2;
                let y = if !reverse_x {
                    self.arrow_point.y + 4 + ya
                } else {
                    self.arrow_point.y - 4
                };
                d.draw_string(&s2, x, y);
            }
        }
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Resistance (ohms)",
                self.max_resistance,
            )),
            1 => {
                let mut ei = crate::elm::EditInfo::text("Slider Text", 0.0);
                ei.widget = crate::elm::EditWidget::Text;
                ei.text = Some(self.slider_text.clone());
                ei.dimensionless = true;
                Some(ei)
            }
            2 => Some(crate::elm::EditInfo::checkbox(
                "Show Values",
                0.0,
                (self.base.flags & POT_FLAG_SHOW_VALUES) != 0,
            )),
            // Not in the Java dialog, which had a real Scrollbar for the
            // wiper. Appended so the wiper stays editable without one.
            3 => Some(
                crate::elm::EditInfo::text("Wiper Position", self.position)
                    .with_dimensionless(true),
            ),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 => self.max_resistance = ei.value,
            1 => {
                if let Some(t) = ei.text_value() {
                    self.slider_text = t;
                }
            }
            2 => {
                if ei.checked() {
                    self.base.flags |= POT_FLAG_SHOW_VALUES;
                } else {
                    self.base.flags &= !POT_FLAG_SHOW_VALUES;
                }
            }
            3 => self.set_position(ei.value),
            _ => {}
        }
    }
}

// =========================================================================
// TransformerElm
// =========================================================================

/// `TransformerElm.FLAG_REVERSE`.
pub const TRANSFORMER_FLAG_REVERSE: i32 = 4;

/// The shortest transformer (plain or custom) that placing or resizing
/// makes. The coils are drawn 12 either side of the middle of the part, so a
/// shorter one has them outside its own posts.
const TRANSFORMER_MIN_LENGTH: i32 = 32;

/// Where a placed or resized transformer's end may go when pulled towards
/// `(x, y)` from its other end: `None` when the part would be shorter than
/// [`TRANSFORMER_MIN_LENGTH`], otherwise the pointer with the vertical offset
/// (the winding gap) cut to the length.
///
/// The original took any gap, but `setPoints` measures `dn` along the
/// diagonal before flattening the part, which pushes the two coils together as
/// the gap outgrows the length: at 48 long and 192 tall they are 5 units
/// apart and draw as a single line. Every transformer in the bundled examples
/// is 48–80 long with a gap of at most 48. Loaded files keep whatever shape
/// they were saved with.
fn transformer_end(fixed: (i32, i32), x: i32, y: i32) -> Option<(i32, i32)> {
    let length = (x - fixed.0).abs();
    if length < TRANSFORMER_MIN_LENGTH {
        return None;
    }
    let dy = y - fixed.1;
    Some((x, fixed.1 + dy.signum() * dy.abs().min(length)))
}

/// `TransformerElm` — a two-winding transformer with two internal nodes, one
/// per winding's far end.
///
/// The windings are modelled with the trapezoidal companion of the coupled
/// inductor equations, which is why the coefficients are computed in `stamp`
/// (they depend on the timestep) and the history terms in `start_iteration`.
pub struct TransformerElm {
    pub base: crate::elm::Base,
    pub inductance: f64,
    pub ratio: f64,
    pub coupling_coef: f64,
    pub current: [f64; 2],
    pub curcount: [f64; 2],
    pub polarity: i32,
    pub width: i32,
    pub cur_source_value: [f64; 2],
    pub a: [f64; 4],
    pub pt_ends: [Point; 4],
    pub pt_coil: [Point; 4],
    pub pt_core: [Point; 4],
    pub dots: Option<[Point; 2]>,
}

impl TransformerElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = TransformerElm {
            base: crate::elm::Base::at(x, y),
            inductance: 4.0,
            ratio: 1.0,
            coupling_coef: 0.999,
            current: [0.0; 2],
            curcount: [0.0; 2],
            polarity: 1,
            width: 32,
            cur_source_value: [0.0; 2],
            a: [0.0; 4],
            pt_ends: [Point::new(0, 0); 4],
            pt_coil: [Point::new(0, 0); 4],
            pt_core: [Point::new(0, 0); 4],
            dots: None,
        };
        e.base.no_diagonal = true;
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let mut e = TransformerElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.width = 32.max(iabs(y2 - y1));
        e.inductance = toks.next_f64()?;
        e.ratio = toks.next_f64()?;
        e.current[0] = toks.next_f64()?;
        e.current[1] = toks.next_f64()?;
        e.coupling_coef = toks.next_f64().unwrap_or(0.999);
        e.polarity = if f & TRANSFORMER_FLAG_REVERSE != 0 {
            -1
        } else {
            1
        };
        Some(e)
    }

    pub fn is_trapezoidal(&self) -> bool {
        self.base.flags & crate::elm::passive::CAP_FLAG_BACK_EULER == 0
    }
}

impl Elm for TransformerElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Transformer
    }
    fn dump_type(&self) -> i32 {
        'T' as i32
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {} {}",
            self.dump_base(),
            self.inductance,
            self.ratio,
            self.current[0],
            self.current[1],
            self.coupling_coef
        )
    }

    fn post_count(&self) -> usize {
        4
    }

    fn post(&self, n: usize) -> Point {
        self.pt_ends[n]
    }

    fn set_points(&mut self) {
        self.base_set_points();
        let (point1, mut point2) = (self.base.point1, self.base.point2);
        point2.y = point1.y;
        self.base.point2 = point2;
        let dsign = self.base.dsign as f64;
        let width = self.width as f64;
        let mut pt_ends = [Point::new(0, 0); 4];
        let mut pt_coil = [Point::new(0, 0); 4];
        let mut pt_core = [Point::new(0, 0); 4];
        pt_ends[0] = point1;
        pt_ends[1] = point2;
        pt_ends[2] = interp_point_offset(point1, point2, 0.0, -dsign * width);
        pt_ends[3] = interp_point_offset(point1, point2, 1.0, -dsign * width);
        let dn = self.base.dn;
        let ce = 0.5 - 12.0 / dn;
        let cd = 0.5 - 2.0 / dn;
        let mut i = 0;
        while i != 4 {
            pt_coil[i] = interp_point(pt_ends[i], pt_ends[i + 1], ce);
            pt_coil[i + 1] = interp_point(pt_ends[i], pt_ends[i + 1], 1.0 - ce);
            pt_core[i] = interp_point(pt_ends[i], pt_ends[i + 1], cd);
            pt_core[i + 1] = interp_point(pt_ends[i], pt_ends[i + 1], 1.0 - cd);
            i += 2;
        }
        let mut dots = None;
        if self.polarity == -1 {
            let dotp = (7.0 / width).abs();
            let mut d = [Point::new(0, 0); 2];
            d[0] = interp_point_offset(pt_coil[0], pt_coil[2], dotp, -7.0 * dsign);
            d[1] = interp_point_offset(pt_coil[3], pt_coil[1], dotp, -7.0 * dsign);
            pt_ends.swap(1, 3);
            pt_coil.swap(1, 3);
            dots = Some(d);
        }
        self.pt_ends = pt_ends;
        self.pt_coil = pt_coil;
        self.pt_core = pt_core;
        self.dots = dots;
    }

    fn drag(&mut self, _grid_size: i32, x: i32, y: i32) {
        // `TransformerElm.drag`: the vertical component of the drag becomes
        // the gap between the windings (`width = max(32, |yy - y|)`), and a
        // drag that never leaves the starting column collapses the element to
        // zero size — the primary is forced onto `point1.y`, so a "vertical"
        // transformer has coincident posts and divides its geometry by zero.
        // The port also collapses a part shorter than
        // `TRANSFORMER_MIN_LENGTH` and cuts the gap to the length; see
        // `transformer_end`.
        let (bx, by) = (self.base.x, self.base.y);
        let (nx, ny) = transformer_end((bx, by), x, y).unwrap_or((bx, by));
        self.width = 32.max((ny - by).abs());
        self.base.x2 = nx;
        self.base.y2 = ny;
        self.set_points();
    }

    /// The ends may not share a column, for the reason `drag` gives, and the
    /// winding gap is re-derived from them the way `undump` derives it
    /// (`max(32, |y2 - y|)`). The original's `movePoint` left the gap as it
    /// was, so a resized transformer changed shape when the file was reloaded.
    fn move_point(&mut self, n: usize, x: i32, y: i32) -> bool {
        let (other_x, other_y) = if n == 0 {
            (self.base.x2, self.base.y2)
        } else {
            (self.base.x, self.base.y)
        };
        if x == other_x {
            return false;
        }
        let old_width = self.width;
        self.width = 32.max((y - other_y).abs());
        if self.base_move_point(n, x, y) {
            return true;
        }
        self.width = old_width;
        self.set_points();
        false
    }

    /// The vertical offset between the ends is the winding gap, so the
    /// handles are not straightened; they obey the placing rules of
    /// `transformer_end` instead.
    fn resize(&mut self, _grid_size: i32, n: usize, x: i32, y: i32) -> bool {
        let fixed = if n == 0 {
            (self.base.x2, self.base.y2)
        } else {
            (self.base.x, self.base.y)
        };
        match transformer_end(fixed, x, y) {
            Some((x, y)) => self.move_point(n, x, y),
            None => false,
        }
    }

    fn reset(&mut self) {
        // The current-source values are cleared too: `calculateCurrent` can run
        // (through `setNodeVoltage`) while analysing the circuit, before
        // `startIteration`, when one of the winding ends is node 0.
        self.current = [0.0; 2];
        for v in self.base.volts.iter_mut() {
            *v = 0.0;
        }
        self.curcount = [0.0; 2];
        self.cur_source_value = [0.0; 2];
    }

    fn stamp(&mut self, st: &mut State) {
        // v1 = L1 di1/dt + M  di2/dt
        // v2 = M  di1/dt + L2 di2/dt
        // inverted, then integrated with the trapezoidal rule, gives a Norton
        // equivalent per winding plus a VCCS into the other winding.
        let l1 = self.inductance;
        let l2 = self.inductance * self.ratio * self.ratio;
        let m = self.coupling_coef * (l1 * l2).sqrt();
        let deti = 1.0 / (l1 * l2 - m * m);
        let ts = if self.is_trapezoidal() {
            st.time_step / 2.0
        } else {
            st.time_step
        };
        self.a[0] = l2 * deti * ts;
        self.a[1] = -m * deti * ts;
        self.a[2] = -m * deti * ts;
        self.a[3] = l1 * deti * ts;
        let n = self.base.nodes.clone();
        st.stamp_conductance(n[0], n[2], self.a[0]);
        st.stamp_vccs(n[0], n[2], n[1], n[3], self.a[1]);
        st.stamp_vccs(n[1], n[3], n[0], n[2], self.a[2]);
        st.stamp_conductance(n[1], n[3], self.a[3]);
        for ni in n.iter().take(4) {
            st.stamp_right_side_changes(*ni);
        }
    }

    fn start_iteration(&mut self, _st: &mut State) {
        let vd1 = self.base.volts[0] - self.base.volts[2];
        let vd2 = self.base.volts[1] - self.base.volts[3];
        if self.is_trapezoidal() {
            self.cur_source_value[0] = vd1 * self.a[0] + vd2 * self.a[1] + self.current[0];
            self.cur_source_value[1] = vd1 * self.a[2] + vd2 * self.a[3] + self.current[1];
        } else {
            self.cur_source_value[0] = self.current[0];
            self.cur_source_value[1] = self.current[1];
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let n = self.base.nodes.clone();
        st.stamp_current_source(n[0], n[2], self.cur_source_value[0]);
        st.stamp_current_source(n[1], n[3], self.cur_source_value[1]);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let vd1 = self.base.volts[0] - self.base.volts[2];
        let vd2 = self.base.volts[1] - self.base.volts[3];
        self.current[0] = vd1 * self.a[0] + vd2 * self.a[1] + self.cur_source_value[0];
        self.current[1] = vd1 * self.a[2] + vd2 * self.a[3] + self.cur_source_value[1];
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n < 2 {
            return -self.current[n];
        }
        self.current[n - 2]
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        compare_pair(n1, n2, 0, 2) || compare_pair(n1, n2, 1, 3)
    }

    fn get_scope_text(&self, _v: i32) -> String {
        format!("transformer 1:{}", units::show_format(self.ratio))
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        put(arr, 0, "transformer".to_string());
        put(
            arr,
            1,
            format!("L = {}", units::get_unit_text(self.inductance, "H")),
        );
        put(arr, 2, format!("Ratio = 1:{}", self.ratio));
        put(
            arr,
            3,
            format!(
                "Vd1 = {}",
                units::get_voltage_text(self.base.volts[0] - self.base.volts[2])
            ),
        );
        put(
            arr,
            4,
            format!(
                "Vd2 = {}",
                units::get_voltage_text(self.base.volts[1] - self.base.volts[3])
            ),
        );
        put(
            arr,
            5,
            format!("I1 = {}", units::get_current_text(self.current[0])),
        );
        put(
            arr,
            6,
            format!("I2 = {}", units::get_current_text(self.current[1])),
        );
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = self.needs_highlight(ctx);
        for i in 0..4 {
            let c = ctx.voltage_color(self.base.volts[i], hl);
            d.set_color(&c);
            let (a, b) = (self.pt_ends[i], self.pt_coil[i]);
            draw_thick_line(d, a, b);
        }
        for i in 0..2 {
            let w = self.current[i] * (self.base.volts[i] - self.base.volts[i + 2]);
            if let Some(c) = ctx.power_color(w, hl) {
                d.set_color(&c);
            }
            let hs = self.base.dsign * if i == 1 { -6 * self.polarity } else { 6 };
            let (a, b) = (self.pt_coil[i], self.pt_coil[i + 2]);
            let (v1, v2) = (self.base.volts[i], self.base.volts[i + 2]);
            self.draw_coil(d, ctx, hs, a, b, v1, v2);
        }
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        for i in 0..2 {
            let (a, b) = (self.pt_core[i], self.pt_core[i + 2]);
            draw_thick_line(d, a, b);
            if let Some(dots) = &self.dots {
                d.fill_oval(dots[i].x - 2, dots[i].y - 2, 5, 5);
            }
            let cur = self.current[i];
            self.curcount[i] = crate::elm::dot_count_add(cur, self.curcount[i], ctx.s);
        }
        for i in 0..2 {
            let cc = self.curcount[i];
            let (e0, c0, c2, e2) = (
                self.pt_ends[i],
                self.pt_coil[i],
                self.pt_coil[i + 2],
                self.pt_ends[i + 2],
            );
            self.draw_dots_range(d, ctx, e0, c0, cc);
            self.draw_dots_range(d, ctx, c0, c2, cc);
            self.draw_dots_range(d, ctx, e2, c2, -cc);
        }
        self.draw_posts(d, ctx);
        let last = if self.polarity == 1 { 3 } else { 1 };
        let (a, b) = (self.pt_ends[0], self.pt_ends[last]);
        self.set_bbox_pts(a, b, 0.0);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Primary Inductance (H)",
                self.inductance,
            )),
            1 => Some(crate::elm::EditInfo::text("Ratio", self.ratio).with_dimensionless(true)),
            2 => Some(
                crate::elm::EditInfo::text("Coupling Coefficient", self.coupling_coef)
                    .with_dimensionless(true),
            ),
            3 => Some(crate::elm::EditInfo::checkbox(
                "Trapezoidal Approximation",
                0.0,
                self.is_trapezoidal(),
            )),
            4 => Some(crate::elm::EditInfo::checkbox(
                "Swap Secondary Polarity",
                0.0,
                self.polarity == -1,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 if ei.value > 0.0 => {
                self.inductance = ei.value;
            }
            1 if ei.value > 0.0 => {
                self.ratio = ei.value;
            }
            2 => {
                if ei.value > 0.0 && ei.value < 1.0 {
                    self.coupling_coef = ei.value;
                }
            }
            3 => {
                if ei.checked() {
                    self.base.flags &= !crate::elm::passive::CAP_FLAG_BACK_EULER;
                } else {
                    self.base.flags |= crate::elm::passive::CAP_FLAG_BACK_EULER;
                }
            }
            4 => {
                self.polarity = if ei.checked() { -1 } else { 1 };
                if ei.checked() {
                    self.base.flags |= TRANSFORMER_FLAG_REVERSE;
                } else {
                    self.base.flags &= !TRANSFORMER_FLAG_REVERSE;
                }
                self.set_points();
            }
            _ => {}
        }
    }

    fn shortcut(&self) -> char {
        'T'
    }
}

// =========================================================================
// TappedTransformerElm
// =========================================================================

/// `TappedTransformerElm` — a transformer whose secondary is centre tapped.
///
/// The secondary is modelled as two half-windings which are also coupled to
/// each other, so the stamp is a 3×3 system rather than a 2×2 one.
pub struct TappedTransformerElm {
    pub base: crate::elm::Base,
    pub inductance: f64,
    pub ratio: f64,
    pub coupling_coef: f64,
    pub current: [f64; 4],
    pub curcount: [f64; 4],
    pub a: [f64; 9],
    pub cur_source_value: [f64; 3],
    pub voltdiff: [f64; 3],
    pub pt_ends: [Point; 5],
    pub pt_coil: [Point; 5],
    pub pt_core: [Point; 4],
}

impl TappedTransformerElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut base = crate::elm::Base::at(x, y);
        // `noDiagonal = true`, as both Java constructors set it: the element
        // supports any axis-aligned orientation (vertical included), but the
        // creation drag must lock onto one axis or `set_points` divides by a
        // zero-distance diagonal it never sees in the original.
        base.no_diagonal = true;
        TappedTransformerElm {
            base,
            inductance: 4.0,
            ratio: 1.0,
            coupling_coef: 0.99,
            current: [0.0; 4],
            curcount: [0.0; 4],
            a: [0.0; 9],
            cur_source_value: [0.0; 3],
            voltdiff: [0.0; 3],
            pt_ends: [Point::new(0, 0); 5],
            pt_coil: [Point::new(0, 0); 5],
            pt_core: [Point::new(0, 0); 4],
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let mut e = TappedTransformerElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.inductance = toks.next_f64()?;
        e.ratio = toks.next_f64()?;
        e.current[0] = toks.next_f64()?;
        e.current[1] = toks.next_f64()?;
        e.current[2] = toks.next_f64().unwrap_or(0.0);
        e.coupling_coef = toks.next_f64().unwrap_or(0.99);
        Some(e)
    }

    pub fn is_trapezoidal(&self) -> bool {
        self.base.flags & crate::elm::passive::CAP_FLAG_BACK_EULER == 0
    }
}

impl Elm for TappedTransformerElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::TappedTransformer
    }
    fn dump_type(&self) -> i32 {
        169
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {} {} {}",
            self.dump_base(),
            self.inductance,
            self.ratio,
            self.current[0],
            self.current[1],
            self.current[2],
            self.coupling_coef
        )
    }

    fn post_count(&self) -> usize {
        5
    }

    fn post(&self, n: usize) -> Point {
        self.pt_ends[n]
    }

    fn set_points(&mut self) {
        self.base_set_points();
        // Unlike the plain transformer the original does not flatten
        // `point2` onto `point1.y`: a centre-tapped transformer supports all
        // four orientations, and `no_diagonal` (set by both constructors)
        // keeps the drag on one axis, so `dn` is never zero. Flattening here
        // turned a vertical element into coincident posts, and the division
        // by their distance then painted coil lines out to the origin.
        let (point1, point2) = (self.base.point1, self.base.point2);
        let hs = 32i32;
        let mut pt_ends = [Point::new(0, 0); 5];
        let mut pt_coil = [Point::new(0, 0); 5];
        let mut pt_core = [Point::new(0, 0); 4];
        pt_ends[0] = point1;
        pt_ends[2] = point2;
        pt_ends[1] = interp_point_offset(point1, point2, 0.0, (-hs * 2) as f64);
        pt_ends[3] = interp_point_offset(point1, point2, 1.0, (-hs) as f64);
        pt_ends[4] = interp_point_offset(point1, point2, 1.0, (-hs * 2) as f64);
        let dn = self.base.dn;
        let ce = 0.5 - 12.0 / dn;
        let cd = 0.5 - 2.0 / dn;
        pt_coil[0] = interp_point(point1, point2, ce);
        pt_coil[1] = interp_point_offset(point1, point2, ce, (-hs * 2) as f64);
        pt_coil[2] = interp_point(point1, point2, 1.0 - ce);
        pt_coil[3] = interp_point_offset(point1, point2, 1.0 - ce, (-hs) as f64);
        pt_coil[4] = interp_point_offset(point1, point2, 1.0 - ce, (-hs * 2) as f64);
        for i in 0..2 {
            let b = (-hs * i as i32 * 2) as f64;
            pt_core[i] = interp_point_offset(point1, point2, cd, b);
            pt_core[i + 2] = interp_point_offset(point1, point2, 1.0 - cd, b);
        }
        self.pt_ends = pt_ends;
        self.pt_coil = pt_coil;
        self.pt_core = pt_core;
    }

    fn reset(&mut self) {
        self.current = [0.0; 4];
        for v in self.base.volts.iter_mut() {
            *v = 0.0;
        }
        self.curcount = [0.0; 4];
        self.cur_source_value = [0.0; 3];
    }

    fn stamp(&mut self, st: &mut State) {
        // v1 = L1 di1/dt + M1 di2/dt + M1 di3/dt
        // v2 = M1 di1/dt + L2 di2/dt + M2 di3/dt
        // v3 = M1 di1/dt + M2 di2/dt + L2 di3/dt
        let l1 = self.inductance;
        // The secondary is split in half, so each half has half the turns and
        // a quarter of the inductance.
        let l2 = self.inductance * self.ratio * self.ratio / 4.0;
        let m1 = self.coupling_coef * (l1 * l2).sqrt();
        // Mutual inductance between the two halves of the secondary equals the
        // self-inductance of either half, reduced by the coupling.
        let m2 = self.coupling_coef * l2;
        self.a[0] = l2 + m2;
        self.a[1] = -m1;
        self.a[2] = -m1;
        self.a[3] = -m1;
        self.a[4] = (l1 * l2 - m1 * m1) / (l2 - m2);
        self.a[5] = (m1 * m1 - l1 * m2) / (l2 - m2);
        self.a[6] = -m1;
        self.a[7] = self.a[5];
        self.a[8] = self.a[4];
        let det = l1 * (l2 + m2) - 2.0 * m1 * m1;
        let ts = if self.is_trapezoidal() {
            st.time_step / 2.0
        } else {
            st.time_step
        };
        for v in self.a.iter_mut() {
            *v *= ts / det;
        }
        let n = self.base.nodes.clone();
        st.stamp_conductance(n[0], n[1], self.a[0]);
        st.stamp_vccs(n[0], n[1], n[2], n[3], self.a[1]);
        st.stamp_vccs(n[0], n[1], n[3], n[4], self.a[2]);

        st.stamp_vccs(n[2], n[3], n[0], n[1], self.a[3]);
        st.stamp_conductance(n[2], n[3], self.a[4]);
        st.stamp_vccs(n[2], n[3], n[3], n[4], self.a[5]);

        st.stamp_vccs(n[3], n[4], n[0], n[1], self.a[6]);
        st.stamp_vccs(n[3], n[4], n[2], n[3], self.a[7]);
        st.stamp_conductance(n[3], n[4], self.a[8]);

        for ni in n.iter().take(5) {
            st.stamp_right_side_changes(*ni);
        }
    }

    fn start_iteration(&mut self, _st: &mut State) {
        self.voltdiff[0] = self.base.volts[0] - self.base.volts[1];
        self.voltdiff[1] = self.base.volts[2] - self.base.volts[3];
        self.voltdiff[2] = self.base.volts[3] - self.base.volts[4];
        for i in 0..3 {
            self.cur_source_value[i] = self.current[i];
            if self.is_trapezoidal() {
                for j in 0..3 {
                    self.cur_source_value[i] += self.a[i * 3 + j] * self.voltdiff[j];
                }
            }
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let n = self.base.nodes.clone();
        st.stamp_current_source(n[0], n[1], self.cur_source_value[0]);
        st.stamp_current_source(n[2], n[3], self.cur_source_value[1]);
        st.stamp_current_source(n[3], n[4], self.cur_source_value[2]);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        self.voltdiff[0] = self.base.volts[0] - self.base.volts[1];
        self.voltdiff[1] = self.base.volts[2] - self.base.volts[3];
        self.voltdiff[2] = self.base.volts[3] - self.base.volts[4];
        for i in 0..3 {
            self.current[i] = self.cur_source_value[i];
            for j in 0..3 {
                self.current[i] += self.a[i * 3 + j] * self.voltdiff[j];
            }
        }
        // current of the tap wire
        self.current[3] = self.current[1] - self.current[2];
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        match n {
            0 => -self.current[0],
            1 => self.current[0],
            2 => -self.current[1],
            3 => self.current[3],
            _ => self.current[2],
        }
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        compare_pair(n1, n2, 0, 1)
            || compare_pair(n1, n2, 2, 3)
            || compare_pair(n1, n2, 3, 4)
            || compare_pair(n1, n2, 2, 4)
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        put(arr, 0, "transformer".to_string());
        put(
            arr,
            1,
            format!("L = {}", units::get_unit_text(self.inductance, "H")),
        );
        put(arr, 2, format!("Ratio = {}", self.ratio));
        put(
            arr,
            3,
            format!(
                "Vd1 = {}",
                units::get_voltage_text(self.base.volts[0] - self.base.volts[2])
            ),
        );
        put(
            arr,
            4,
            format!(
                "Vd2 = {}",
                units::get_voltage_text(self.base.volts[1] - self.base.volts[3])
            ),
        );
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = self.needs_highlight(ctx);
        for i in 0..5 {
            let c = ctx.voltage_color(self.base.volts[i], hl);
            d.set_color(&c);
            let (a, b) = (self.pt_ends[i], self.pt_coil[i]);
            draw_thick_line(d, a, b);
        }
        for i in 0..4 {
            if i == 1 {
                continue;
            }
            let w = self.current[i] * (self.base.volts[i] - self.base.volts[i + 1]);
            if let Some(c) = ctx.power_color(w, hl) {
                d.set_color(&c);
            }
            let hs = if i > 1 { -6 } else { 6 };
            let (a, b) = (self.pt_coil[i], self.pt_coil[i + 1]);
            let (v1, v2) = (self.base.volts[i], self.base.volts[i + 1]);
            self.draw_coil(d, ctx, hs, a, b, v1, v2);
        }
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        for i in (0..4).step_by(2) {
            let (a, b) = (self.pt_core[i], self.pt_core[i + 1]);
            draw_thick_line(d, a, b);
        }
        for i in 0..4 {
            let cur = self.current[i];
            self.curcount[i] = crate::elm::dot_count_add(cur, self.curcount[i], ctx.s);
        }
        let cc = self.curcount;
        let (e0, c0, c1, e1) = (
            self.pt_ends[0],
            self.pt_coil[0],
            self.pt_coil[1],
            self.pt_ends[1],
        );
        self.draw_dots_range(d, ctx, e0, c0, cc[0]);
        self.draw_dots_range(d, ctx, c0, c1, cc[0]);
        self.draw_dots_range(d, ctx, c1, e1, cc[0]);

        let (e2, c2, c3, e3, c4, e4) = (
            self.pt_ends[2],
            self.pt_coil[2],
            self.pt_coil[3],
            self.pt_ends[3],
            self.pt_coil[4],
            self.pt_ends[4],
        );
        self.draw_dots_range(d, ctx, e2, c2, cc[1]);
        self.draw_dots_range(d, ctx, c2, c3, cc[1]);
        self.draw_dots_range(d, ctx, c3, e3, cc[3]);
        self.draw_dots_range(d, ctx, c3, c4, cc[2]);
        self.draw_dots_range(d, ctx, c4, e4, cc[2]);

        self.draw_posts(d, ctx);
        let (a, b) = (self.pt_ends[0], self.pt_ends[4]);
        self.set_bbox_pts(a, b, 0.0);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Primary Inductance (H)",
                self.inductance,
            )),
            1 => Some(crate::elm::EditInfo::text("Ratio", self.ratio).with_dimensionless(true)),
            2 => Some(
                crate::elm::EditInfo::text("Coupling Coefficient", self.coupling_coef)
                    .with_dimensionless(true),
            ),
            3 => Some(crate::elm::EditInfo::checkbox(
                "Trapezoidal Approximation",
                0.0,
                self.is_trapezoidal(),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 if ei.value > 0.0 => {
                self.inductance = ei.value;
            }
            1 if ei.value > 0.0 => {
                self.ratio = ei.value;
            }
            2 => {
                if ei.value > 0.0 && ei.value < 1.0 {
                    self.coupling_coef = ei.value;
                }
            }
            3 => {
                if ei.checked() {
                    self.base.flags &= !crate::elm::passive::CAP_FLAG_BACK_EULER;
                } else {
                    self.base.flags |= crate::elm::passive::CAP_FLAG_BACK_EULER;
                }
            }
            _ => {}
        }
    }
}

// =========================================================================
// CustomTransformerElm
// =========================================================================

/// `CustomTransformerElm` — an n-winding transformer driven by a description
/// string such as `1,1:1` (two primaries in series, one secondary), `+` for a
/// tapped join, `-n` for reversed polarity.
pub struct CustomTransformerElm {
    pub base: crate::elm::Base,
    pub coil_currents: Vec<f64>,
    pub coil_inductances: Vec<f64>,
    pub coil_cur_counts: Vec<f64>,
    pub coil_cur_source_values: Vec<f64>,
    pub coil_polarities: Vec<f64>,
    pub node_currents: Vec<f64>,
    pub node_cur_counts: Vec<f64>,
    /// Node number of the first node of each coil (the second node is `n + 1`).
    pub coil_nodes: Vec<usize>,
    pub coil_count: usize,
    pub node_count: usize,
    /// Number of coils before the `:` in the description.
    pub primary_coils: usize,
    pub node_points: Vec<Point>,
    pub node_taps: Vec<Point>,
    pub pt_core: [Point; 4],
    pub description: String,
    pub inductance: f64,
    pub coupling_coef: f64,
    pub need_dots: bool,
    pub dots: Option<Vec<Point>>,
    pub width: i32,
    /// Inverted inductance matrix, scaled by the timestep.
    pub xform: Vec<f64>,
}

impl CustomTransformerElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = CustomTransformerElm {
            base: crate::elm::Base::at(x, y),
            coil_currents: Vec::new(),
            coil_inductances: Vec::new(),
            coil_cur_counts: Vec::new(),
            coil_cur_source_values: Vec::new(),
            coil_polarities: Vec::new(),
            node_currents: Vec::new(),
            node_cur_counts: Vec::new(),
            coil_nodes: Vec::new(),
            coil_count: 0,
            node_count: 0,
            primary_coils: 0,
            node_points: Vec::new(),
            node_taps: Vec::new(),
            pt_core: [Point::new(0, 0); 4],
            description: "1,1:1".to_string(),
            inductance: 4.0,
            coupling_coef: 0.999,
            need_dots: false,
            dots: None,
            width: 32,
            xform: Vec::new(),
        };
        e.base.no_diagonal = true;
        e.parse_description("1,1:1");
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let mut e = CustomTransformerElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.width = 32;
        e.inductance = toks.next_f64()?;
        e.coupling_coef = toks.next_f64()?;
        let str_ = toks.next()?;
        e.description = crate::models::unescape(&str_);
        let coil_count = toks.next_i32()?;
        if coil_count < 0 {
            return None;
        }
        e.coil_currents = vec![0.0; coil_count as usize];
        for i in 0..coil_count as usize {
            e.coil_currents[i] = toks.next_f64()?;
        }
        if !e.parse_description_owned() {
            return None;
        }
        Some(e)
    }

    fn parse_description_owned(&mut self) -> bool {
        let d = self.description.clone();
        self.parse_description(&d)
    }

    /// `parseDescription(desc)`. Returns false on a malformed description, in
    /// which case the element keeps whatever it had before.
    pub fn parse_description(&mut self, desc: &str) -> bool {
        let toks = split_desc(desc);

        // Count coils and nodes first.
        let mut coil_count = 0usize;
        let mut node_count = 0i32;
        for t in &toks {
            if t == "+" {
                node_count -= 1;
            }
            if t == "," || t == "+" || t == ":" {
                continue;
            }
            node_count += 2;
            coil_count += 1;
        }
        if coil_count == 0 || node_count <= 0 {
            return false;
        }
        let node_count = node_count as usize;

        // Preserve the coil currents when the coil count is unchanged; an
        // undump depends on that.
        if self.coil_currents.len() != coil_count {
            self.coil_currents = vec![0.0; coil_count];
        }
        self.coil_count = coil_count;
        self.node_count = node_count;
        self.coil_inductances = vec![0.0; coil_count];
        self.coil_cur_counts = vec![0.0; coil_count];
        self.coil_cur_source_values = vec![0.0; coil_count];
        self.coil_polarities = vec![0.0; coil_count];
        self.coil_nodes = vec![0usize; coil_count];
        self.node_points = vec![Point::new(0, 0); node_count];
        self.node_taps = vec![Point::new(0, 0); node_count];
        self.node_currents = vec![0.0; node_count];
        self.node_cur_counts = vec![0.0; node_count];
        self.xform = vec![0.0; coil_count * coil_count];

        // Second pass: lay out the coils.
        let mut node_num = 0usize;
        let mut coil_num = 0usize;
        self.primary_coils = 0;
        let mut secondary = false;
        self.need_dots = false;
        let mut i = 0usize;
        loop {
            let tok = match toks.get(i) {
                Some(t) => t.clone(),
                None => return false,
            };
            i += 1;
            let n: f64 = match tok.parse() {
                Ok(v) => v,
                Err(_) => return false,
            };
            if n == 0.0 {
                return false;
            }
            self.coil_nodes[coil_num] = node_num;
            self.coil_inductances[coil_num] = n * n * self.inductance;
            self.coil_polarities[coil_num] = 1.0;
            if n < 0.0 {
                self.coil_polarities[coil_num] = -1.0;
                self.need_dots = true;
            }
            node_num += 2;
            coil_num += 1;
            if !secondary {
                self.primary_coils = coil_num;
            }
            if i >= toks.len() {
                break;
            }
            let tok = toks[i].clone();
            i += 1;
            if tok == "," {
                continue;
            }
            if tok == "+" {
                node_num -= 1;
                continue;
            }
            if tok == ":" {
                if secondary {
                    return false;
                }
                secondary = true;
                continue;
            }
            return false;
        }
        self.alloc_nodes();
        self.set_points();
        true
    }

    fn post_count_usize(&self) -> usize {
        self.node_count
    }
}

impl Elm for CustomTransformerElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::CustomTransformer
    }
    fn dump_type(&self) -> i32 {
        406
    }

    fn dump(&self) -> String {
        let mut s = format!(
            "{} {} {} {} {} ",
            self.dump_base(),
            self.inductance,
            self.coupling_coef,
            crate::models::escape(&self.description),
            self.coil_count
        );
        for i in 0..self.coil_count {
            s += &format!("{} ", self.coil_currents[i]);
        }
        s
    }

    fn post_count(&self) -> usize {
        self.post_count_usize()
    }

    fn post(&self, n: usize) -> Point {
        self.node_points[n]
    }

    fn set_points(&mut self) {
        if self.node_count == 0 {
            return;
        }
        self.base_set_points();
        self.base.point2.y = self.base.point1.y;
        let (point1, point2) = (self.base.point1, self.base.point2);
        let primary_nodes = if self.primary_coils == self.coil_count {
            self.node_count
        } else {
            self.coil_nodes[self.primary_coils]
        };
        let dn = ((point1.x - point2.x) as f64).abs();
        self.base.dn = dn;
        if dn == 0.0 {
            return;
        }
        let ce = 0.5 - 12.0 / dn;
        let cd = 0.5 - 2.0 / dn;
        let mut max_width = 0.0f64;
        // Two passes: the first measures the widest tap offset, the second
        // lays everything out against it.
        for step in 0..2 {
            let mut c = 0usize;
            let mut offset = 0.0f64;
            for i in 0..self.node_count {
                if i == primary_nodes {
                    offset = 0.0;
                }
                if step == 1 {
                    if i == primary_nodes.saturating_sub(1) || i == self.node_count - 1 {
                        offset = max_width;
                    }
                    let f = if i < primary_nodes { 0.0 } else { 1.0 };
                    self.node_points[i] = interp_point_offset(point1, point2, f, -offset);
                    let f = if i < primary_nodes { ce } else { 1.0 - ce };
                    self.node_taps[i] = interp_point_offset(point1, point2, f, -offset);
                }
                max_width = max_width.max(offset);
                let nn = if c < self.coil_count {
                    Some(self.coil_nodes[c])
                } else {
                    None
                };
                if nn == Some(i) {
                    // This is the first node of a coil, make room.
                    c += 1;
                    offset += self.width as f64;
                } else {
                    // This is the last node of a coil, make a small gap.
                    offset += 16.0;
                }
            }
        }
        let mut pt_core = [Point::new(0, 0); 4];
        let mut i = 0;
        while i != 4 {
            let h = if i == 2 { -max_width } else { 0.0 };
            pt_core[i] = interp_point_offset(point1, point2, cd, h);
            pt_core[i + 1] = interp_point_offset(point1, point2, 1.0 - cd, h);
            i += 2;
        }
        self.pt_core = pt_core;

        if self.need_dots {
            let dotp = (7.0 / self.width as f64).abs();
            let mut dots = Vec::with_capacity(self.coil_count);
            for i in 0..self.coil_count {
                let n = self.coil_nodes[i];
                let f = if self.coil_polarities[i] > 0.0 {
                    dotp
                } else {
                    1.0 - dotp
                };
                let off = if i < self.primary_coils { -7.0 } else { 7.0 };
                dots.push(interp_point_offset(
                    self.node_taps[n],
                    self.node_taps[n + 1],
                    f,
                    off,
                ));
            }
            self.dots = Some(dots);
        } else {
            self.dots = None;
        }
    }

    fn drag(&mut self, _grid_size: i32, x: i32, y: i32) {
        // `CustomTransformerElm.drag`: the same refusal as the plain
        // transformer. Its `set_points` flattens the windings onto
        // `point1.y` and measures `dn` from the x difference alone, so a
        // drag that never left the starting column would give every post
        // the same point and divide the coil layout by zero. (The width
        // line the plain class has is commented out in the original.) The
        // port extends the refusal to parts shorter than
        // `TRANSFORMER_MIN_LENGTH`, whose coils would fall outside the posts;
        // the height does not matter here, since the coils are a fixed size.
        let (bx, by) = (self.base.x, self.base.y);
        let (nx, ny) = if (x - bx).abs() < TRANSFORMER_MIN_LENGTH {
            (bx, by)
        } else {
            (x, y)
        };
        self.base.x2 = nx;
        self.base.y2 = ny;
        self.set_points();
    }

    /// The ends may not share a column, for the reason `drag` gives.
    fn move_point(&mut self, n: usize, x: i32, y: i32) -> bool {
        let other_x = if n == 0 { self.base.x2 } else { self.base.x };
        x != other_x && self.base_move_point(n, x, y)
    }

    /// Like `drag`, resizing does not straighten the part (`set_points`
    /// flattens it onto the first end's row whatever the second end's height)
    /// and refuses a part shorter than `TRANSFORMER_MIN_LENGTH`.
    fn resize(&mut self, _grid_size: i32, n: usize, x: i32, y: i32) -> bool {
        let other_x = if n == 0 { self.base.x2 } else { self.base.x };
        (x - other_x).abs() >= TRANSFORMER_MIN_LENGTH && self.move_point(n, x, y)
    }

    fn reset(&mut self) {
        for v in self.coil_currents.iter_mut() {
            *v = 0.0;
        }
        for v in self.coil_cur_source_values.iter_mut() {
            *v = 0.0;
        }
        for v in self.coil_cur_counts.iter_mut() {
            *v = 0.0;
        }
        for v in self.base.volts.iter_mut() {
            *v = 0.0;
        }
        for v in self.node_currents.iter_mut() {
            *v = 0.0;
        }
        for v in self.node_cur_counts.iter_mut() {
            *v = 0.0;
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n = self.coil_count;
        if n == 0 {
            return;
        }
        // One row per coil: v_i = L_i di_i/dt + sum_j M_ij di_j/dt.
        let mut xm = vec![0.0f64; n * n];
        for i in 0..n {
            xm[i * n + i] = self.coil_inductances[i];
        }
        for i in 0..n {
            for j in 0..i {
                let v = self.coupling_coef
                    * (self.coil_inductances[i] * self.coil_inductances[j]).sqrt()
                    * self.coil_polarities[i]
                    * self.coil_polarities[j];
                xm[i * n + j] = v;
                xm[j * n + i] = v;
            }
        }
        invert_matrix(&mut xm, n);
        let ts = if self.is_trapezoidal() {
            st.time_step / 2.0
        } else {
            st.time_step
        };
        let nodes = self.base.nodes.clone();
        let coil_nodes = self.coil_nodes.clone();
        for i in 0..n {
            for j in 0..n {
                xm[i * n + j] *= ts;
                let ni = coil_nodes[i];
                let nj = coil_nodes[j];
                if i == j {
                    st.stamp_conductance(nodes[ni], nodes[ni + 1], xm[i * n + i]);
                } else {
                    st.stamp_vccs(
                        nodes[ni],
                        nodes[ni + 1],
                        nodes[nj],
                        nodes[nj + 1],
                        xm[i * n + j],
                    );
                }
            }
        }
        self.xform = xm;
        for ni in nodes.iter().take(self.node_count) {
            st.stamp_right_side_changes(*ni);
        }
    }

    fn start_iteration(&mut self, _st: &mut State) {
        let n = self.coil_count;
        for i in 0..n {
            let mut val = self.coil_currents[i];
            if self.is_trapezoidal() {
                for j in 0..n {
                    let k = self.coil_nodes[j];
                    let vd = self.base.volts[k] - self.base.volts[k + 1];
                    val += vd * self.xform[i * n + j];
                }
            }
            self.coil_cur_source_values[i] = val;
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let nodes = self.base.nodes.clone();
        let coil_nodes = self.coil_nodes.clone();
        for (i, &n) in coil_nodes.iter().take(self.coil_count).enumerate() {
            st.stamp_current_source(nodes[n], nodes[n + 1], self.coil_cur_source_values[i]);
        }
    }

    fn calculate_current(&mut self, _st: &mut State) {
        for v in self.node_currents.iter_mut() {
            *v = 0.0;
        }
        let n = self.coil_count;
        for i in 0..n {
            let mut val = self.coil_cur_source_values[i];
            if self.xform.len() == n * n {
                for j in 0..n {
                    let k = self.coil_nodes[j];
                    let vd = self.base.volts[k] - self.base.volts[k + 1];
                    val += vd * self.xform[i * n + j];
                }
            }
            self.coil_currents[i] = val;
            let ni = self.coil_nodes[i];
            self.node_currents[ni] += val;
            self.node_currents[ni + 1] -= val;
        }
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        -self.node_currents[n]
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        (0..self.coil_count)
            .any(|i| compare_pair(n1, n2, self.coil_nodes[i], self.coil_nodes[i] + 1))
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        put(arr, 0, "transformer (custom)".to_string());
        put(
            arr,
            1,
            format!("L = {}", units::get_unit_text(self.inductance, "H")),
        );
        for i in 0..self.coil_count {
            if 2 + i * 2 >= arr.len() {
                break;
            }
            let ni = self.coil_nodes[i];
            put(
                arr,
                2 + i * 2,
                format!(
                    "Vd{} = {}",
                    i + 1,
                    units::get_voltage_text(self.base.volts[ni] - self.base.volts[ni + 1])
                ),
            );
            put(
                arr,
                3 + i * 2,
                format!(
                    "I{} = {}",
                    i + 1,
                    units::get_current_text(self.coil_currents[i])
                ),
            );
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = self.needs_highlight(ctx);
        for i in 0..self.post_count() {
            let c = ctx.voltage_color(self.base.volts[i], hl);
            d.set_color(&c);
            let (a, b) = (self.node_points[i], self.node_taps[i]);
            draw_thick_line(d, a, b);
        }
        for i in 0..self.coil_count {
            let n = self.coil_nodes[i];
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            let w = self.coil_currents[i] * (self.base.volts[n] - self.base.volts[n + 1]);
            if let Some(c) = ctx.power_color(w, hl) {
                d.set_color(&c);
            }
            let hs = if i >= self.primary_coils { -6 } else { 6 };
            let (a, b) = (self.node_taps[n], self.node_taps[n + 1]);
            let (v1, v2) = (self.base.volts[n], self.base.volts[n + 1]);
            self.draw_coil(d, ctx, hs, a, b, v1, v2);
            if let Some(dots) = &self.dots {
                let c = if hl {
                    ctx.s.select_color.clone()
                } else {
                    ctx.s.light_gray_color.clone()
                };
                d.set_color(&c);
                d.fill_oval(dots[i].x - 2, dots[i].y - 2, 5, 5);
            }
        }
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        for i in 0..2 {
            let (a, b) = (self.pt_core[i], self.pt_core[i + 2]);
            draw_thick_line(d, a, b);
        }
        for i in 0..self.coil_count {
            let cur = self.coil_currents[i];
            self.coil_cur_counts[i] =
                crate::elm::dot_count_add(cur, self.coil_cur_counts[i], ctx.s);
            let ni = self.coil_nodes[i];
            let (a, b) = (self.node_taps[ni], self.node_taps[ni + 1]);
            let cc = self.coil_cur_counts[i];
            self.draw_dots_range(d, ctx, a, b, cc);
        }
        for i in 0..self.node_count {
            let cur = self.node_currents[i];
            self.node_cur_counts[i] =
                crate::elm::dot_count_add(cur, self.node_cur_counts[i], ctx.s);
            let (a, b) = (self.node_points[i], self.node_taps[i]);
            let cc = self.node_cur_counts[i];
            self.draw_dots_range(d, ctx, a, b, cc);
        }
        self.draw_posts(d, ctx);
        let (a, b) = (self.node_points[0], self.node_points[self.node_count - 1]);
        self.set_bbox_pts(a, b, 0.0);
        let (c, e) = (self.pt_core[0], self.pt_core[3]);
        self.adjust_bbox_pts(c, e);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Base Inductance (H)",
                self.inductance,
            )),
            1 => {
                let mut ei =
                    crate::elm::EditInfo::text("Description (customtransformer.html)", 0.0);
                ei.text = Some(self.description.clone());
                ei.no_sliders = true;
                ei.dimensionless = true;
                Some(ei)
            }
            2 => Some(
                crate::elm::EditInfo::text("Coupling Coefficient", self.coupling_coef)
                    .with_dimensionless(true),
            ),
            3 => Some(crate::elm::EditInfo::checkbox(
                "Trapezoidal Approximation",
                0.0,
                self.is_trapezoidal(),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 if ei.value > 0.0 => {
                self.inductance = ei.value;
                self.parse_description_owned();
            }
            1 => {
                if let Some(s) = ei.text_value() {
                    if s != self.description {
                        // A rejected description leaves the old one in place,
                        // as the original did after showing its alert.
                        let old = self.description.clone();
                        if self.parse_description(&s) {
                            self.description = s;
                        } else {
                            self.parse_description(&old);
                        }
                        self.set_points();
                    }
                }
            }
            2 => {
                if ei.value > 0.0 && ei.value < 1.0 {
                    self.coupling_coef = ei.value;
                    self.parse_description_owned();
                }
            }
            3 => {
                if ei.checked() {
                    self.base.flags &= !crate::elm::passive::CAP_FLAG_BACK_EULER;
                } else {
                    self.base.flags |= crate::elm::passive::CAP_FLAG_BACK_EULER;
                }
                self.parse_description_owned();
            }
            _ => {}
        }
    }

    fn shortcut(&self) -> char {
        'X'
    }
}

impl CustomTransformerElm {
    pub fn is_trapezoidal(&self) -> bool {
        self.base.flags & crate::elm::passive::CAP_FLAG_BACK_EULER == 0
    }
}

// =========================================================================
// TransLineElm
// =========================================================================

/// `TransLineElm` — a lossless transmission line modelled as two ideal
/// transformers (one at each end) driven by a pair of delay buffers.
///
/// The buffers are indexed by `ptr`, which advances once per *displayed*
/// timestep (`timeStepCount`), not once per solver step — the original gates
/// the advance on that counter so that a smaller internal timestep does not
/// change the line's delay.
pub struct TransLineElm {
    pub base: crate::elm::Base,
    pub delay: f64,
    pub imped: f64,
    pub width: i32,
    pub voltage_l: Vec<f64>,
    pub voltage_r: Vec<f64>,
    pub len_steps: i32,
    pub ptr: i32,
    pub posts: [Point; 4],
    pub inner: [Point; 4],
    pub volt_source1: i32,
    pub volt_source2: i32,
    pub current1: f64,
    pub current2: f64,
    pub cur_count1: f64,
    pub cur_count2: f64,
    pub last_step_count: usize,
    /// Last `sim.maxTimeStep` seen; `reset()` has no access to the solver, so
    /// the value is remembered from `stamp`.
    pub max_time_step: f64,
    /// A line created in the editor takes its delay from the timestep, which
    /// only becomes known once the solver stamps it.
    pub delay_is_default: bool,
    /// Grid pitch, read by `setPoints` for the inner rail separation.
    pub grid_size: i32,
}

impl TransLineElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = TransLineElm {
            base: crate::elm::Base::at(x, y),
            delay: 1000.0 * DEFAULT_MAX_TIME_STEP,
            imped: 75.0,
            width: 0,
            voltage_l: Vec::new(),
            voltage_r: Vec::new(),
            len_steps: 0,
            ptr: 0,
            posts: [Point::new(0, 0); 4],
            inner: [Point::new(0, 0); 4],
            volt_source1: 0,
            volt_source2: 0,
            current1: 0.0,
            current2: 0.0,
            cur_count1: 0.0,
            cur_count2: 0.0,
            last_step_count: 0,
            max_time_step: DEFAULT_MAX_TIME_STEP,
            delay_is_default: true,
            grid_size: 16,
        };
        e.base.no_diagonal = true;
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let delay = toks.next_f64()?;
        let imped = toks.next_f64()?;
        let width = toks.next_i32()?;
        // next slot is for resistance (losses), which is not implemented
        let _ = toks.next()?;
        let mut e = TransLineElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.delay = delay;
        e.imped = imped;
        e.width = width;
        e.delay_is_default = false;
        e.base.no_diagonal = true;
        Some(e)
    }

    /// Re-derive the delay buffer from the solver's maximum timestep.
    fn configure(&mut self, max_time_step: f64) {
        if max_time_step == 0.0 || !max_time_step.is_finite() {
            return;
        }
        self.max_time_step = max_time_step;
        if self.delay_is_default {
            self.delay = 1000.0 * max_time_step;
            self.delay_is_default = false;
        }
        let len_steps = (self.delay / max_time_step) as i32;
        if len_steps == self.len_steps {
            return;
        }
        self.len_steps = len_steps;
        if len_steps > 100000 {
            self.voltage_l = Vec::new();
            self.voltage_r = Vec::new();
        } else {
            self.voltage_l = vec![0.0; len_steps.max(0) as usize];
            self.voltage_r = vec![0.0; len_steps.max(0) as usize];
        }
        self.ptr = 0;
    }

    fn buffers_ok(&self) -> bool {
        self.len_steps > 0
            && self.voltage_l.len() == self.len_steps as usize
            && self.voltage_r.len() == self.len_steps as usize
    }
}

impl Elm for TransLineElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::TransLine
    }
    fn dump_type(&self) -> i32 {
        171
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.dump_base(),
            self.delay,
            self.imped,
            self.width,
            0.0
        )
    }

    fn post_count(&self) -> usize {
        4
    }

    fn internal_node_count(&self) -> usize {
        2
    }

    fn post(&self, n: usize) -> Point {
        self.posts[n]
    }

    fn set_points(&mut self) {
        self.base_set_points();
        let (dx, dy) = (self.base.dx, self.base.dy);
        let ds = if dy == 0 { isign(dx) } else { -isign(dy) };
        let (point1, point2) = (self.base.point1, self.base.point2);
        let w = self.width as f64;
        let p3 = interp_point_offset(point1, point2, 0.0, -w * ds as f64);
        let p4 = interp_point_offset(point1, point2, 1.0, -w * ds as f64);
        // Half a grid square separates the two inner rails from the outer ones.
        let sep = (self.grid_size / 2) as f64;
        let p5 = interp_point_offset(point1, point2, 0.0, -(w / 2.0 - sep) * ds as f64);
        let p6 = interp_point_offset(point1, point2, 1.0, -(w / 2.0 - sep) * ds as f64);
        let p7 = interp_point_offset(point1, point2, 0.0, -(w / 2.0 + sep) * ds as f64);
        let p8 = interp_point_offset(point1, point2, 1.0, -(w / 2.0 + sep) * ds as f64);
        // The lower-numbered points are the ones on the bottom, so an
        // unconnected end attaches to ground first.
        self.posts = [p3, p4, point1, point2];
        self.inner = [p7, p8, p5, p6];
    }

    fn drag(&mut self, grid_size: i32, x: i32, y: i32) {
        // `TransLineElm.drag`: the line snaps to whichever axis the drag
        // travelled further, and the rail separation `width` takes the other
        // offset. The original's minimum was one grid square, but the hatched
        // body between the rails is one grid square wide whatever the
        // separation, so a straight drag put the posts on the body's corners
        // and drew a bare strip (the bundled examples use 48–80). The port's
        // minimum is two grid squares, which leaves a lead on each side.
        let (bx, by) = {
            let b = self.base();
            (b.x, b.y)
        };
        let w1 = grid_size.max((y - by).abs());
        let w2 = grid_size.max((x - bx).abs());
        let (nx, ny) = if w1 > w2 { (bx, y) } else { (x, by) };
        self.width = (2 * grid_size).max(if w1 > w2 { w2 } else { w1 });
        {
            let b = self.base_mut();
            b.x2 = nx;
            b.y2 = ny;
        }
        self.set_points();
    }

    fn reset(&mut self) {
        let max_ts = self.max_time_step;
        for v in self.base.volts.iter_mut() {
            *v = 0.0;
        }
        self.base.curcount = 0.0;
        self.configure(max_ts);
        if self.len_steps > 0 && self.buffers_ok() {
            for v in self.voltage_l.iter_mut() {
                *v = 0.0;
            }
            for v in self.voltage_r.iter_mut() {
                *v = 0.0;
            }
        }
        self.ptr = 0;
        self.last_step_count = 0;
        self.cur_count1 = 0.0;
        self.cur_count2 = 0.0;
    }

    fn set_voltage_source(&mut self, n: usize, v: i32) {
        if n == 0 {
            self.volt_source1 = v;
        } else {
            self.volt_source2 = v;
        }
    }

    fn set_current(&mut self, v: i32, c: f64) {
        if v == self.volt_source1 {
            self.current1 = c;
        } else {
            self.current2 = c;
        }
    }

    fn voltage_source_count(&self) -> usize {
        2
    }

    fn stamp(&mut self, st: &mut State) {
        self.configure(st.max_time_step);
        let n = self.base.nodes.clone();
        st.stamp_voltage_source_dynamic(n[4], n[0], self.volt_source1.max(0) as usize);
        st.stamp_voltage_source_dynamic(n[5], n[1], self.volt_source2.max(0) as usize);
        st.stamp_resistor(n[2], n[4], self.imped);
        st.stamp_resistor(n[3], n[5], self.imped);
    }

    fn start_iteration(&mut self, st: &mut State) {
        // Calculate the voltages, currents sent over the wire.
        if !self.buffers_ok() {
            // Java only reached this state through its "delay too large"
            // check; a delay shorter than one timestep leaves lenSteps at 0,
            // which the original indexes into (and which would panic here),
            // so the port simply does nothing instead.
            if self.len_steps > 100000 {
                st.stop_message = Some("Transmission line delay too large!".to_string());
            }
            return;
        }
        let ptr = self.ptr as usize;
        let v = &self.base.volts;
        self.voltage_l[ptr] = v[2] - v[0] + v[2] - v[4];
        self.voltage_r[ptr] = v[3] - v[1] + v[3] - v[5];
    }

    fn do_step(&mut self, st: &mut State) {
        if !self.buffers_ok() {
            return;
        }
        let next_ptr = ((self.ptr + 1) % self.len_steps) as usize;
        let n = self.base.nodes.clone();
        st.update_voltage_source(
            n[4],
            n[0],
            self.volt_source1.max(0) as usize,
            -self.voltage_r[next_ptr],
        );
        st.update_voltage_source(
            n[5],
            n[1],
            self.volt_source2.max(0) as usize,
            -self.voltage_l[next_ptr],
        );
        if self.base.volts[0].abs() > 1e-5 || self.base.volts[1].abs() > 1e-5 {
            st.stop_message = Some("Need to ground transmission line!".to_string());
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        if st.time_step_count == self.last_step_count || self.len_steps <= 0 {
            return;
        }
        self.last_step_count = st.time_step_count;
        self.ptr = (self.ptr + 1) % self.len_steps;
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        match n {
            0 => self.current1,
            2 => -self.current1,
            3 => -self.current2,
            _ => self.current2,
        }
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        put(arr, 0, "transmission line".to_string());
        put(arr, 1, units::get_unit_text(self.imped, units::OHM_STRING));
        // velocity factor for RG-58 cable (65%)
        put(
            arr,
            2,
            format!(
                "length = {}",
                units::get_unit_text(0.65 * 2.9979e8 * self.delay, "m")
            ),
        );
        put(
            arr,
            3,
            format!("delay = {}", units::get_unit_text(self.delay, "s")),
        );
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (p0, p3) = (self.posts[0], self.posts[3]);
        self.set_bbox_pts(p0, p3, 0.0);
        let hl = self.needs_highlight(ctx);
        let segments = (self.base.dn / 2.0) as i32;
        let ix0 = self.ptr - 1 + self.len_steps;
        let segf = 1.0 / segments.max(1) as f64;
        d.set_color(&Color::DARK_GRAY);
        let (i2, i1) = (self.inner[2], self.inner[1]);
        d.fill_rect(i2.x, i2.y, i1.x - i2.x + 2, i1.y - i2.y + 2);
        for i in 0..4 {
            let c = ctx.voltage_color(self.base.volts[i], hl);
            d.set_color(&c);
            let (a, b) = (self.posts[i], self.inner[i]);
            draw_thick_line(d, a, b);
        }
        if self.buffers_ok() && segments > 0 {
            for i in 0..segments {
                let ix1 = ((ix0 - self.len_steps * i / segments) % self.len_steps) as usize;
                let idx2 = ((ix0 - self.len_steps * (segments - 1 - i) / segments) % self.len_steps)
                    as usize;
                let v = (self.voltage_l[ix1] + self.voltage_r[idx2]) / 2.0;
                let c = ctx.voltage_color(v, hl);
                d.set_color(&c);
                let ps1 = interp_point(self.inner[0], self.inner[1], i as f64 * segf);
                let ps2 = interp_point(self.inner[2], self.inner[3], i as f64 * segf);
                d.draw_line(ps1.x, ps1.y, ps2.x, ps2.y);
                let ps1 = interp_point(self.inner[2], self.inner[3], (i + 1) as f64 * segf);
                draw_thick_line(d, ps1, ps2);
            }
        }
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        let (a, b) = (self.inner[0], self.inner[1]);
        draw_thick_line(d, a, b);

        // The dot phases run in opposite directions on the two ends.
        self.cur_count1 = crate::elm::dot_count_add(-self.current1, self.cur_count1, ctx.s);
        self.cur_count2 = crate::elm::dot_count_add(self.current2, self.cur_count2, ctx.s);
        let (cc1, cc2) = (self.cur_count1, self.cur_count2);
        if !ctx.is_dragging() {
            let (p0, i0, p2, i2, p1, i1, p3, i3) = (
                self.posts[0],
                self.inner[0],
                self.posts[2],
                self.inner[2],
                self.posts[1],
                self.inner[1],
                self.posts[3],
                self.inner[3],
            );
            self.draw_dots_range(d, ctx, p0, i0, cc1);
            self.draw_dots_range(d, ctx, p2, i2, -cc1);
            self.draw_dots_range(d, ctx, p1, i1, -cc2);
            self.draw_dots_range(d, ctx, p3, i3, cc2);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("Delay (s)", self.delay)),
            1 => Some(crate::elm::EditInfo::text("Impedance (ohms)", self.imped)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 if ei.value > 0.0 => {
                self.delay = ei.value;
                self.delay_is_default = false;
                self.reset();
            }
            1 if ei.value > 0.0 => {
                self.imped = ei.value;
                self.reset();
            }
            _ => {}
        }
    }
}

// =========================================================================
// RelayElm
// =========================================================================

/// `RelayElm.FLAG_SWAP_COIL`.
pub const RELAY_FLAG_SWAP_COIL: i32 = 1;

/// `RelayElm` — a coil that pulls a set of changeover contacts.
///
/// The pole positions are not snapped: `d_position` interpolates between the
/// two throws so the contact resistance can be stamped as soon as the armature
/// starts moving, with `i_position` selecting which throw is actually
/// connected below 10 % and above 90 %.
pub struct RelayElm {
    pub base: crate::elm::Base,
    pub inductance: f64,
    pub ind: Inductor,
    pub r_on: f64,
    pub r_off: f64,
    pub on_current: f64,
    pub coil_r: f64,
    pub coil_posts: [Point; 2],
    pub coil_leads: [Point; 2],
    pub swposts: Vec<[Point; 3]>,
    pub swpoles: Vec<[Point; 3]>,
    pub pt_switch: Vec<Point>,
    pub lines: Vec<Point>,
    pub coil_current: f64,
    pub switch_current: Vec<f64>,
    pub coil_cur_count: f64,
    pub switch_cur_count: Vec<f64>,
    pub d_position: f64,
    pub i_position: i32,
    pub pole_count: i32,
    pub openhs: i32,
}

impl RelayElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut ind = Inductor::new();
        ind.setup(0.2, 0.0, crate::elm::passive::CAP_FLAG_BACK_EULER);
        let mut e = RelayElm {
            base: crate::elm::Base::at(x, y),
            inductance: 0.2,
            ind,
            r_on: 0.05,
            r_off: 1e6,
            on_current: 0.02,
            coil_r: 20.0,
            coil_posts: [Point::new(0, 0); 2],
            coil_leads: [Point::new(0, 0); 2],
            swposts: Vec::new(),
            swpoles: Vec::new(),
            pt_switch: Vec::new(),
            lines: Vec::new(),
            coil_current: 0.0,
            switch_current: Vec::new(),
            coil_cur_count: 0.0,
            switch_cur_count: Vec::new(),
            d_position: 0.0,
            i_position: 0,
            pole_count: 1,
            openhs: 0,
        };
        e.base.no_diagonal = true;
        e.setup_poles();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let pole_count = toks.next_i32()?;
        let inductance = toks.next_f64()?;
        let coil_current = toks.next_f64()?;
        let r_on = toks.next_f64()?;
        let r_off = toks.next_f64()?;
        let on_current = toks.next_f64()?;
        let coil_r = toks.next_f64()?;
        let mut e = RelayElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.pole_count = pole_count;
        e.inductance = inductance;
        e.coil_current = coil_current;
        e.r_on = r_on;
        e.r_off = r_off;
        e.on_current = on_current;
        e.coil_r = coil_r;
        e.ind.setup(
            inductance,
            coil_current,
            crate::elm::passive::CAP_FLAG_BACK_EULER,
        );
        e.setup_poles();
        Some(e)
    }

    fn setup_poles(&mut self) {
        let p = self.pole_count.max(1) as usize;
        if self.switch_current.len() != p {
            self.switch_current = vec![0.0; p];
            self.switch_cur_count = vec![0.0; p];
        }
        self.openhs = -self.base.dsign * 16;
    }

    fn n_coil1(&self) -> usize {
        3 * self.pole_count.max(1) as usize
    }
    fn n_coil2(&self) -> usize {
        self.n_coil1() + 1
    }
    fn n_coil3(&self) -> usize {
        self.n_coil1() + 2
    }
}

impl Elm for RelayElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Relay
    }
    fn dump_type(&self) -> i32 {
        178
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {} {} {} {}",
            self.dump_base(),
            self.pole_count,
            self.inductance,
            self.coil_current,
            self.r_on,
            self.r_off,
            self.on_current,
            self.coil_r
        )
    }

    fn post_count(&self) -> usize {
        2 + self.pole_count.max(1) as usize * 3
    }

    fn internal_node_count(&self) -> usize {
        1
    }

    fn post(&self, n: usize) -> Point {
        let pc = self.pole_count.max(1) as usize;
        if n < 3 * pc {
            self.swposts[n / 3][n % 3]
        } else {
            self.coil_posts[n - 3 * pc]
        }
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.setup_poles();
        self.alloc_nodes();
        let openhs = self.openhs;
        self.calc_leads(32);
        let (lead1, lead2, point1, point2) = (
            self.base.lead1,
            self.base.lead2,
            self.base.point1,
            self.base.point2,
        );
        let pc = self.pole_count.max(1) as usize;
        self.swposts = vec![[Point::new(0, 0); 3]; pc];
        self.swpoles = vec![[Point::new(0, 0); 3]; pc];
        for i in 0..pc {
            let base_off = -openhs * 3 * i as i32;
            for j in 0..3 {
                let off = match j {
                    0 => base_off,
                    1 => base_off - openhs,
                    _ => base_off + openhs,
                };
                self.swpoles[i][j] = interp_point_offset(lead1, lead2, j as f64 / 2.0, off as f64);
                self.swposts[i][j] =
                    interp_point_offset(point1, point2, j as f64 / 2.0, off as f64);
            }
        }

        // coil
        let x = if self.base.flags & RELAY_FLAG_SWAP_COIL != 0 {
            1.0
        } else {
            0.0
        };
        self.coil_posts[0] = interp_point_offset(point1, point2, x, (openhs * 2) as f64);
        self.coil_posts[1] = interp_point_offset(point1, point2, x, (openhs * 3) as f64);
        self.coil_leads[0] = interp_point_offset(point1, point2, 0.5, (openhs * 2) as f64);
        self.coil_leads[1] = interp_point_offset(point1, point2, 0.5, (openhs * 3) as f64);

        self.pt_switch = vec![Point::new(0, 0); pc];
        self.lines = vec![Point::new(0, 0); pc * 2];
    }

    fn reset(&mut self) {
        let n = self.post_count() + self.internal_node_count();
        for i in 0..n.min(self.base.volts.len()) {
            self.base.volts[i] = 0.0;
        }
        self.base.curcount = 0.0;
        self.ind.reset();
        self.coil_current = 0.0;
        self.coil_cur_count = 0.0;
        for v in self.switch_current.iter_mut() {
            *v = 0.0;
        }
        for v in self.switch_cur_count.iter_mut() {
            *v = 0.0;
        }
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn stamp(&mut self, st: &mut State) {
        // Inductor from coil post 1 to the internal node.
        let (n1, n2, n3) = (self.n_coil1(), self.n_coil2(), self.n_coil3());
        let nodes = self.base.nodes.clone();
        self.ind.stamp(nodes[n1], nodes[n3], st);
        // Resistor from the internal node to coil post 2.
        st.stamp_resistor(nodes[n3], nodes[n2], self.coil_r);
        for ni in nodes.iter().take(self.pole_count.max(1) as usize * 3) {
            st.stamp_non_linear(*ni);
        }
    }

    fn start_iteration(&mut self, _st: &mut State) {
        let voltdiff = self.base.volts[self.n_coil1()] - self.base.volts[self.n_coil3()];
        self.ind.start_iteration(voltdiff);

        // Magic value to balance operate speed with reset speed
        // semi-realistically.
        let magic = 1.3f64;
        let pmult = (magic + 1.0).sqrt();
        let p = self.coil_current * pmult / self.on_current;
        self.d_position = p * p - 1.3;
        self.d_position = self.d_position.clamp(0.0, 1.0);
        self.i_position = if self.d_position < 0.1 {
            0
        } else if self.d_position > 0.9 {
            1
        } else {
            2
        };
    }

    fn do_step(&mut self, st: &mut State) {
        let voltdiff = self.base.volts[self.n_coil1()] - self.base.volts[self.n_coil3()];
        let _ = voltdiff;
        let (n1, n3) = (self.n_coil1(), self.n_coil3());
        let (a, b) = (self.base.nodes[n1], self.base.nodes[n3]);
        self.ind.do_step(a, b, st);
        let pc = self.pole_count.max(1) as usize;
        for p in 0..pc {
            let s0 = 3 * p;
            let r0 = if self.i_position == 0 {
                self.r_on
            } else {
                self.r_off
            };
            let r1 = if self.i_position == 1 {
                self.r_on
            } else {
                self.r_off
            };
            let (a0, a1, a2) = (
                self.base.nodes[s0],
                self.base.nodes[s0 + 1],
                self.base.nodes[s0 + 2],
            );
            st.stamp_resistor(a0, a1, r0);
            st.stamp_resistor(a0, a2, r1);
        }
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let voltdiff = self.base.volts[self.n_coil1()] - self.base.volts[self.n_coil3()];
        self.coil_current = self.ind.calculate_current(voltdiff);

        // Not strictly correct: there is a little current through the open
        // contact as well, which the original also ignored.
        let pc = self.pole_count.max(1) as usize;
        for p in 0..pc {
            if self.i_position == 2 {
                self.switch_current[p] = 0.0;
            } else {
                let s0 = 3 * p;
                let cur = (self.base.volts[s0]
                    - self.base.volts[s0 + self.i_position as usize + 1])
                    / self.r_on;
                self.switch_current[p] = cur;
            }
        }
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let pc = self.pole_count.max(1) as usize;
        if n < 3 * pc {
            let p = n / 3;
            let k = n % 3;
            if k == 0 {
                return -self.switch_current[p];
            }
            if k == 1 + self.i_position as usize {
                return self.switch_current[p];
            }
            return 0.0;
        }
        if n == 3 * pc {
            return -self.coil_current;
        }
        self.coil_current
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        n1 / 3 == n2 / 3
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        put(
            arr,
            0,
            if self.i_position == 0 {
                "relay (off)"
            } else if self.i_position == 1 {
                "relay (on)"
            } else {
                "relay"
            }
            .to_string(),
        );
        let pc = self.pole_count.max(1) as usize;
        let mut ln = 1;
        for i in 0..pc {
            put(
                arr,
                ln,
                format!(
                    "I{} = {}",
                    i + 1,
                    units::get_current_dtext(self.switch_current[i])
                ),
            );
            ln += 1;
        }
        put(
            arr,
            ln,
            format!("coil I = {}", units::get_current_dtext(self.coil_current)),
        );
        ln += 1;
        put(
            arr,
            ln,
            format!(
                "coil Vd = {}",
                units::get_voltage_dtext(
                    self.base.volts[self.n_coil1()] - self.base.volts[self.n_coil2()]
                )
            ),
        );
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = self.needs_highlight(ctx);
        let (n1, n2) = (self.n_coil1(), self.n_coil2());
        for i in 0..2 {
            let c = ctx.voltage_color(self.base.volts[n1 + i], hl);
            d.set_color(&c);
            let (a, b) = (self.coil_leads[i], self.coil_posts[i]);
            draw_thick_line(d, a, b);
        }
        let x = if self.base.flags & RELAY_FLAG_SWAP_COIL != 0 {
            1
        } else {
            0
        };
        if let Some(c) = ctx.power_color(
            self.coil_current * (self.base.volts[n1] - self.base.volts[n2]),
            hl,
        ) {
            d.set_color(&c);
        }
        let (a, b) = (self.coil_leads[x], self.coil_leads[1 - x]);
        let (v1, v2) = (self.base.volts[n1 + x], self.base.volts[n2 - x]);
        self.draw_coil(d, ctx, self.base.dsign * 6, a, b, v1, v2);

        // draw lines
        let pc = self.pole_count.max(1) as usize;
        d.set_color(&Color::DARK_GRAY);
        for i in 0..pc {
            let off1 = if i == 0 {
                self.openhs * 2 + 5 * self.base.dsign - i as i32 * self.openhs * 3
            } else {
                (self.openhs as f64 * (-(i as f64) * 3.0 + 3.0 - 0.5 + self.d_position)) as i32
                    + 5 * self.base.dsign
            };
            let off2 = (self.openhs as f64 * (-(i as f64) * 3.0 - 0.5 + self.d_position)) as i32
                - 5 * self.base.dsign;
            let p1 = interp_point_offset(self.base.point1, self.base.point2, 0.5, off1 as f64);
            let p2 = interp_point_offset(self.base.point1, self.base.point2, 0.5, off2 as f64);
            self.lines[i * 2] = p1;
            self.lines[i * 2 + 1] = p2;
            d.draw_line(p1.x, p1.y, p2.x, p2.y);
        }

        for p in 0..pc {
            let po = p * 3;
            for i in 0..3 {
                let c = ctx.voltage_color(self.base.volts[po + i], hl);
                d.set_color(&c);
                let (a, b) = (self.swposts[p][i], self.swpoles[p][i]);
                draw_thick_line(d, a, b);
            }
            let ps = interp_point(self.swpoles[p][1], self.swpoles[p][2], self.d_position);
            self.pt_switch[p] = ps;
            d.set_color(&Color::LIGHT_GRAY);
            draw_thick_line(d, self.swpoles[p][0], ps);
            let cur = self.switch_current[p];
            self.switch_cur_count[p] =
                crate::elm::dot_count_add(cur, self.switch_cur_count[p], ctx.s);
            let cc = self.switch_cur_count[p];
            let (a, b) = (self.swposts[p][0], self.swpoles[p][0]);
            self.draw_dots_range(d, ctx, a, b, cc);

            if self.i_position != 2 {
                let k = self.i_position as usize + 1;
                let (a, b) = (self.swpoles[p][k], self.swposts[p][k]);
                self.draw_dots_range(d, ctx, a, b, cc);
            }
        }

        self.coil_cur_count =
            crate::elm::dot_count_add(self.coil_current, self.coil_cur_count, ctx.s);
        let cc = self.coil_cur_count;
        let (p0, l0, l1, p1) = (
            self.coil_posts[0],
            self.coil_leads[0],
            self.coil_leads[1],
            self.coil_posts[1],
        );
        self.draw_dots_range(d, ctx, p0, l0, cc);
        self.draw_dots_range(d, ctx, l0, l1, cc);
        self.draw_dots_range(d, ctx, l1, p1, cc);

        self.draw_posts(d, ctx);
        let (a, b) = (self.coil_posts[0], self.coil_leads[1]);
        self.set_bbox_pts(a, b, 0.0);
        let (c, e) = (self.swpoles[pc - 1][0], self.swposts[pc - 1][1]);
        self.adjust_bbox_pts(c, e);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Inductance (H)",
                self.inductance,
            )),
            1 => Some(crate::elm::EditInfo::text(
                "On Resistance (ohms)",
                self.r_on,
            )),
            2 => Some(crate::elm::EditInfo::text(
                "Off Resistance (ohms)",
                self.r_off,
            )),
            3 => Some(crate::elm::EditInfo::text(
                "On Current (A)",
                self.on_current,
            )),
            4 => Some(
                crate::elm::EditInfo::text("Number of Poles", self.pole_count as f64)
                    .with_dimensionless(true),
            ),
            5 => Some(crate::elm::EditInfo::text(
                "Coil Resistance (ohms)",
                self.coil_r,
            )),
            6 => Some(crate::elm::EditInfo::checkbox(
                "Swap Coil Direction",
                0.0,
                self.base.flags & RELAY_FLAG_SWAP_COIL != 0,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 if ei.value > 0.0 => {
                self.inductance = ei.value;
                self.ind.setup(
                    self.inductance,
                    self.coil_current,
                    crate::elm::passive::CAP_FLAG_BACK_EULER,
                );
            }
            1 if ei.value > 0.0 => {
                self.r_on = ei.value;
            }
            2 if ei.value > 0.0 => {
                self.r_off = ei.value;
            }
            3 if ei.value > 0.0 => {
                self.on_current = ei.value;
            }
            4 => {
                if ei.value >= 1.0 {
                    self.pole_count = ei.value as i32;
                    self.set_points();
                }
            }
            5 if ei.value > 0.0 => {
                self.coil_r = ei.value;
            }
            6 => {
                if ei.checked() {
                    self.base.flags |= RELAY_FLAG_SWAP_COIL;
                } else {
                    self.base.flags &= !RELAY_FLAG_SWAP_COIL;
                }
                self.set_points();
            }
            _ => {}
        }
    }

    fn shortcut(&self) -> char {
        'R'
    }
}

// =========================================================================
// FuseElm
// =========================================================================

/// `FuseElm` — a resistor that melts open once its accumulated I²t exceeds the
/// rating.
///
/// The melt is modelled as a heat accumulator: `heat` gains `i²·dt` per step
/// and loses `dt·i2t/3` (the fuse is assumed to dissipate its whole I²t in
/// three seconds). It blows when the accumulator passes `i2t`.
pub struct FuseElm {
    pub base: crate::elm::Base,
    pub resistance: f64,
    pub heat: f64,
    pub i2t: f64,
    pub blown: bool,
}

impl FuseElm {
    pub const BLOWN_RESISTANCE: f64 = 1e9;

    pub fn new(x: i32, y: i32) -> Self {
        FuseElm {
            base: crate::elm::Base::at(x, y),
            // From the Littelfuse 218 datasheet, as the original notes.
            i2t: 6.73,
            resistance: 0.0613,
            heat: 0.0,
            blown: false,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let resistance = toks.next_f64()?;
        let i2t = toks.next_f64()?;
        let heat = toks.next_f64()?;
        let blown = toks.next().map(|s| s == "true").unwrap_or(false);
        Some(FuseElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            resistance,
            heat,
            i2t,
            blown,
        })
    }

    fn get_temp_color(&self, ctx: &DrawCtx, hl: bool) -> Color {
        let c = ctx.voltage_color(self.base.volts[0], hl);
        let temp = self.heat / self.i2t;
        if temp < 0.3333 {
            let val = temp * 3.0;
            let x = ((255.0 * val) as i32).max(0);
            return Color::rgb(
                x + (255 - x) * c.r / 255,
                (255 - x) * c.g / 255,
                (255 - x) * c.b / 255,
            );
        }
        if temp < 0.6667 {
            let x = (((temp - 0.3333) * 3.0 * 255.0) as i32).max(0);
            return Color::rgb(255, x, 0);
        }
        if temp < 1.0 {
            let x = (((temp - 0.6666) * 3.0 * 255.0) as i32).max(0);
            return Color::rgb(255, 255, x);
        }
        Color::WHITE
    }
}

impl Elm for FuseElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Fuse
    }
    fn dump_type(&self) -> i32 {
        404
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.dump_base(),
            self.resistance,
            self.i2t,
            self.heat,
            self.blown
        )
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(16);
    }

    fn reset(&mut self) {
        let n = self.post_count() + self.internal_node_count();
        for i in 0..n.min(self.base.volts.len()) {
            self.base.volts[i] = 0.0;
        }
        self.base.curcount = 0.0;
        self.heat = 0.0;
        self.blown = false;
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_non_linear(n0);
        st.stamp_non_linear(n1);
    }

    fn start_iteration(&mut self, st: &mut State) {
        let i = self.get_current();
        // Accumulate heat, then dissipate it: a fuse is assumed to be able to
        // shed its whole I²t in three seconds.
        self.heat += i * i * st.time_step;
        self.heat -= st.time_step * self.i2t / 3.0;
        if self.heat < 0.0 {
            self.heat = 0.0;
        }
        if self.heat > self.i2t {
            self.blown = true;
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        let r = if self.blown {
            Self::BLOWN_RESISTANCE
        } else {
            self.resistance
        };
        st.stamp_resistor(n0, n1, r);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let r = if self.blown {
            Self::BLOWN_RESISTANCE
        } else {
            self.resistance
        };
        self.base.current = (self.base.volts[0] - self.base.volts[1]) / r;
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        put(
            arr,
            0,
            if self.blown { "fuse (blown)" } else { "fuse" }.to_string(),
        );
        crate::elm::basic_info(self, arr);
        put(
            arr,
            3,
            format!(
                "R = {}",
                units::get_unit_text(self.resistance, units::OHM_STRING)
            ),
        );
        put(arr, 4, format!("I2t = {}", self.i2t));
        if !self.blown {
            put(
                arr,
                5,
                format!("{}% melted", (self.heat * 100.0 / self.i2t) as i32),
            );
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let segments = 16;
        let hs = 6;
        let (point1, point2, lead1, lead2) = (
            self.base.point1,
            self.base.point2,
            self.base.lead1,
            self.base.lead2,
        );
        self.set_bbox_pts(point1, point2, hs as f64);
        self.draw2leads(d, ctx);

        let len = distance(lead1, lead2);
        if len > 0.0 {
            let hl = self.needs_highlight(ctx);
            d.save();
            d.set_line_width(3.0);
            d.transform(
                (lead2.x - lead1.x) as f64 / len,
                (lead2.y - lead1.y) as f64 / len,
                -((lead2.y - lead1.y) as f64) / len,
                (lead2.x - lead1.x) as f64 / len,
                lead1.x as f64,
                lead1.y as f64,
            );
            let c = self.get_temp_color(ctx, hl);
            d.set_color(&c);
            if !self.blown {
                // One stroked sine path; the display list has no path objects,
                // so the segments are emitted individually.
                let mut prev = (0i32, 0i32);
                for i in 1..=segments {
                    let x = (i as f64 * len / segments as f64) as i32;
                    let y = (hs as f64
                        * ((i as f64) * std::f64::consts::PI * 2.0 / segments as f64).sin())
                        as i32;
                    d.draw_line(prev.0, prev.1, x, y);
                    prev = (x, y);
                }
            }
            d.restore();
        }
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("I2t", self.i2t)),
            1 => Some(crate::elm::EditInfo::text("Resistance", self.resistance)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 if ei.value > 0.0 => {
                self.i2t = ei.value;
            }
            1 if ei.value > 0.0 => {
                self.resistance = ei.value;
            }
            _ => {}
        }
    }
}

// =========================================================================
// SparkGapElm
// =========================================================================

/// `SparkGapElm` — two electrodes that break down above a threshold voltage
/// and quench below a holding current.
pub struct SparkGapElm {
    pub base: crate::elm::Base,
    pub resistance: f64,
    pub on_resistance: f64,
    pub off_resistance: f64,
    pub breakdown: f64,
    pub hold_current: f64,
    pub state: bool,
    pub arrow1: crate::geom::Polygon,
    pub arrow2: crate::geom::Polygon,
}

impl SparkGapElm {
    pub fn new(x: i32, y: i32) -> Self {
        SparkGapElm {
            base: crate::elm::Base::at(x, y),
            resistance: 0.0,
            on_resistance: 1e3,
            off_resistance: 1e9,
            breakdown: 1e3,
            hold_current: 0.001,
            state: false,
            arrow1: crate::geom::Polygon::new(),
            arrow2: crate::geom::Polygon::new(),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let on_resistance = toks.next_f64()?;
        let off_resistance = toks.next_f64()?;
        let breakdown = toks.next_f64()?;
        let hold_current = toks.next_f64()?;
        let mut e = SparkGapElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.on_resistance = on_resistance;
        e.off_resistance = off_resistance;
        e.breakdown = breakdown;
        e.hold_current = hold_current;
        Some(e)
    }
}

impl Elm for SparkGapElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::SparkGap
    }
    fn dump_type(&self) -> i32 {
        187
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.dump_base(),
            self.on_resistance,
            self.off_resistance,
            self.breakdown,
            self.hold_current
        )
    }

    fn set_points(&mut self) {
        self.base_set_points();
        let dist = 16.0;
        let alen = 8.0;
        self.calc_leads((dist + alen) as i32);
        let dn = self.base.dn;
        let (point1, point2) = (self.base.point1, self.base.point2);
        if dn == 0.0 {
            return;
        }
        let p1 = interp_point(point1, point2, (dn - alen) / (2.0 * dn));
        self.arrow1 = self.calc_arrow(point1, p1, alen, alen);
        let p1 = interp_point(point1, point2, (dn + alen) / (2.0 * dn));
        self.arrow2 = self.calc_arrow(point2, p1, alen, alen);
    }

    fn reset(&mut self) {
        let n = self.post_count() + self.internal_node_count();
        for i in 0..n.min(self.base.volts.len()) {
            self.base.volts[i] = 0.0;
        }
        self.base.curcount = 0.0;
        self.state = false;
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_non_linear(n0);
        st.stamp_non_linear(n1);
    }

    fn start_iteration(&mut self, _st: &mut State) {
        if self.get_current().abs() < self.hold_current {
            self.state = false;
        }
        let vd = self.base.volts[0] - self.base.volts[1];
        if vd.abs() > self.breakdown {
            self.state = true;
        }
    }

    fn do_step(&mut self, st: &mut State) {
        self.resistance = if self.state {
            self.on_resistance
        } else {
            self.off_resistance
        };
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_resistor(n0, n1, self.resistance);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let vd = self.base.volts[0] - self.base.volts[1];
        self.base.current = vd / self.resistance;
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        put(arr, 0, "spark gap".to_string());
        crate::elm::basic_info(self, arr);
        put(arr, 3, if self.state { "on" } else { "off" }.to_string());
        put(
            arr,
            4,
            format!(
                "Ron = {}",
                units::get_unit_text(self.on_resistance, units::OHM_STRING)
            ),
        );
        put(
            arr,
            5,
            format!(
                "Roff = {}",
                units::get_unit_text(self.off_resistance, units::OHM_STRING)
            ),
        );
        put(
            arr,
            6,
            format!("Vbreakdown = {}", units::get_unit_text(self.breakdown, "V")),
        );
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox_pts(point1, point2, 8.0);
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), true) {
            d.set_color(&c);
        }
        d.fill_polygon(&self.arrow1.xpoints, &self.arrow1.ypoints);
        let c = ctx.voltage_color(self.base.volts[1], hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), true) {
            d.set_color(&c);
        }
        d.fill_polygon(&self.arrow2.xpoints, &self.arrow2.ypoints);
        if self.state {
            self.do_dots(d, ctx);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "On resistance (ohms)",
                self.on_resistance,
            )),
            1 => Some(crate::elm::EditInfo::text(
                "Off resistance (ohms)",
                self.off_resistance,
            )),
            2 => Some(crate::elm::EditInfo::text(
                "Breakdown voltage",
                self.breakdown,
            )),
            3 => Some(crate::elm::EditInfo::text(
                "Holding current (A)",
                self.hold_current,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 if ei.value > 0.0 => {
                self.on_resistance = ei.value;
            }
            1 if ei.value > 0.0 => {
                self.off_resistance = ei.value;
            }
            2 if ei.value > 0.0 => {
                self.breakdown = ei.value;
            }
            3 if ei.value > 0.0 => {
                self.hold_current = ei.value;
            }
            _ => {}
        }
    }
}

// =========================================================================
// MemristorElm
// =========================================================================

/// `MemristorElm` — the linear drift memristor model: the doped region's width
/// moves with the charge that has passed through it, and the resistance
/// interpolates between `r_on` and `r_off` accordingly.
pub struct MemristorElm {
    pub base: crate::elm::Base,
    pub r_on: f64,
    pub r_off: f64,
    pub dope_width: f64,
    pub total_width: f64,
    pub mobility: f64,
    pub resistance: f64,
}

impl MemristorElm {
    pub fn new(x: i32, y: i32) -> Self {
        MemristorElm {
            base: crate::elm::Base::at(x, y),
            r_on: 100.0,
            r_off: 160.0 * 100.0,
            dope_width: 0.0,
            total_width: 10e-9, // meters
            mobility: 1e-10,    // m^2/sV
            resistance: 100.0,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let r_on = toks.next_f64()?;
        let r_off = toks.next_f64()?;
        let dope_width = toks.next_f64()?;
        let total_width = toks.next_f64()?;
        let mobility = toks.next_f64()?;
        let mut e = MemristorElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.r_on = r_on;
        e.r_off = r_off;
        e.dope_width = dope_width;
        e.total_width = total_width;
        e.mobility = mobility;
        if let Some(c) = toks.next_f64() {
            e.base.current = c;
        }
        Some(e)
    }
}

impl Elm for MemristorElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Memristor
    }
    fn dump_type(&self) -> i32 {
        'm' as i32
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {} {} {}",
            self.dump_base(),
            self.r_on,
            self.r_off,
            self.dope_width,
            self.total_width,
            self.mobility,
            self.base.current
        )
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(32);
    }

    fn reset(&mut self) {
        // Note the original does not clear the node voltages here; the doped
        // region is the memristor's whole state.
        self.dope_width = 0.0;
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn calculate_current(&mut self, _st: &mut State) {
        self.base.current = (self.base.volts[0] - self.base.volts[1]) / self.resistance;
    }

    fn start_iteration(&mut self, st: &mut State) {
        let wd = self.dope_width / self.total_width;
        self.dope_width +=
            st.time_step * self.mobility * self.r_on * self.base.current / self.total_width;
        self.dope_width = self.dope_width.clamp(0.0, self.total_width);
        self.resistance = self.r_on * wd + self.r_off * (1.0 - wd);
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_non_linear(n0);
        st.stamp_non_linear(n1);
    }

    fn do_step(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_resistor(n0, n1, self.resistance);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        put(arr, 0, "memristor".to_string());
        crate::elm::basic_info(self, arr);
        put(
            arr,
            3,
            format!(
                "R = {}",
                units::get_unit_text(self.resistance, units::OHM_STRING)
            ),
        );
        put(
            arr,
            4,
            format!("P = {}", units::get_unit_text(self.get_power(), "W")),
        );
    }

    fn get_scope_value(&self, x: i32) -> f64 {
        if x == VAL_R {
            self.resistance
        } else {
            if x == crate::scope::VAL_CURRENT {
                self.get_current()
            } else if x == crate::scope::VAL_POWER {
                self.get_power()
            } else {
                self.get_voltage_diff()
            }
        }
    }

    fn get_scope_units(&self, x: i32) -> i32 {
        if x == VAL_R {
            crate::scope::UNITS_OHMS
        } else if x == crate::scope::VAL_CURRENT {
            crate::scope::UNITS_A
        } else if x == crate::scope::VAL_POWER {
            crate::scope::UNITS_W
        } else {
            crate::scope::UNITS_V
        }
    }

    fn can_show_value_in_scope(&self, v: i32) -> bool {
        v == VAL_R
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let segments = 6;
        let mut ox = 0;
        let (v1, v2) = (self.base.volts[0], self.base.volts[1]);
        let hs = 2 + (8.0 * (1.0 - self.dope_width / self.total_width)) as i32;
        let (point1, point2, lead1, lead2) = (
            self.base.point1,
            self.base.point2,
            self.base.lead1,
            self.base.lead2,
        );
        self.set_bbox_pts(point1, point2, hs as f64);
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let segf = 1.0 / segments as f64;
        let mut i = 0;
        while i <= segments {
            let mut nx = if (i & 1) == 0 { 1 } else { -1 };
            if i == segments {
                nx = 0;
            }
            let v = v1 + (v2 - v1) * i as f64 / segments as f64;
            let c = ctx.voltage_color(v, hl);
            d.set_color(&c);
            let ps1 = interp_point_offset(lead1, lead2, i as f64 * segf, (hs * ox) as f64);
            let ps2 = interp_point_offset(lead1, lead2, i as f64 * segf, (hs * nx) as f64);
            draw_thick_line(d, ps1, ps2);
            if i == segments {
                break;
            }
            let ps1 = interp_point_offset(lead1, lead2, (i + 1) as f64 * segf, (hs * nx) as f64);
            draw_thick_line(d, ps1, ps2);
            ox = nx;
            i += 1;
        }
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Min Resistance (ohms)",
                self.r_on,
            )),
            1 => Some(crate::elm::EditInfo::text(
                "Max Resistance (ohms)",
                self.r_off,
            )),
            2 => Some(crate::elm::EditInfo::text(
                "Width of Doped Region (nm)",
                self.dope_width * 1e9,
            )),
            3 => Some(crate::elm::EditInfo::text(
                "Total Width (nm)",
                self.total_width * 1e9,
            )),
            4 => Some(crate::elm::EditInfo::text(
                "Mobility (um^2/(s*V))",
                self.mobility * 1e12,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 => self.r_on = ei.value,
            1 => self.r_off = ei.value,
            2 => self.dope_width = ei.value * 1e-9,
            3 => self.total_width = ei.value * 1e-9,
            4 => self.mobility = ei.value * 1e-12,
            _ => {}
        }
    }
}

// =========================================================================
// DCMotorElm
// =========================================================================

/// `DCMotorElm` — a brushed DC motor, modelled as a small *simulated* circuit
/// rather than as equations.
///
/// The electrical side is an inductor and a resistor in series with a
/// back-EMF source; the mechanical side is the same pair again, driven by a
/// torque-controlled source. The inertia inductor's current *is* the speed,
/// which is why `calculateCurrent` copies it there.
pub struct DCMotorElm {
    pub base: crate::elm::Base,
    pub ind: Inductor,
    pub ind_inertia: Inductor,
    pub resistance: f64,
    pub inductance: f64,
    /// Torque constant (Nm/A).
    pub k: f64,
    /// Back-EMF constant (Vs/rad).
    pub kb: f64,
    /// Moment of inertia (kg·m²).
    pub j: f64,
    /// Friction coefficient (Nms/rad).
    pub b: f64,
    pub gear_ratio: f64,
    pub tau: f64,
    pub angle: f64,
    pub speed: f64,
    pub coil_current: f64,
    pub inertia_current: f64,
    pub volt_sources: [i32; 2],
    pub motor_center: Point,
}

impl DCMotorElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut ind = Inductor::new();
        let mut ind_inertia = Inductor::new();
        ind.setup(0.5, 0.0, crate::elm::passive::CAP_FLAG_BACK_EULER);
        ind_inertia.setup(0.02, 0.0, crate::elm::passive::CAP_FLAG_BACK_EULER);
        DCMotorElm {
            base: crate::elm::Base::at(x, y),
            ind,
            ind_inertia,
            resistance: 1.0,
            inductance: 0.5,
            k: 0.15,
            kb: 0.15,
            j: 0.02,
            b: 0.05,
            gear_ratio: 1.0,
            tau: 0.0,
            angle: std::f64::consts::PI / 2.0,
            speed: 0.0,
            coil_current: 0.0,
            inertia_current: 0.0,
            volt_sources: [0; 2],
            motor_center: Point::new(0, 0),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let inductance = toks.next_f64()?;
        let resistance = toks.next_f64()?;
        let k = toks.next_f64()?;
        let kb = toks.next_f64()?;
        let j = toks.next_f64()?;
        let b = toks.next_f64()?;
        let gear_ratio = toks.next_f64()?;
        let tau = toks.next_f64()?;
        let mut e = DCMotorElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.inductance = inductance;
        e.resistance = resistance;
        e.k = k;
        e.kb = kb;
        e.j = j;
        e.b = b;
        e.gear_ratio = gear_ratio;
        e.tau = tau;
        e.ind
            .setup(inductance, 0.0, crate::elm::passive::CAP_FLAG_BACK_EULER);
        e.ind_inertia
            .setup(j, 0.0, crate::elm::passive::CAP_FLAG_BACK_EULER);
        Some(e)
    }

    /// `interpPointFix` — like `interpPoint` but with the perpendicular offset
    /// given directly rather than normalised, and rounded rather than floored.
    fn interp_point_fix(a: Point, b: Point, f: f64, g: f64) -> Point {
        let gx = b.y - a.y;
        let gy = a.x - b.x;
        Point::new(
            (a.x as f64 * (1.0 - f) + b.x as f64 * f + g * gx as f64).round() as i32,
            (a.y as f64 * (1.0 - f) + b.y as f64 * f + g * gy as f64).round() as i32,
        )
    }
}

impl Elm for DCMotorElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::DcMotor
    }
    fn dump_type(&self) -> i32 {
        415
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {} {} {} {} {}",
            self.dump_base(),
            self.inductance,
            self.resistance,
            self.k,
            self.kb,
            self.j,
            self.b,
            self.gear_ratio,
            self.tau
        )
    }

    fn post_count(&self) -> usize {
        2
    }

    fn internal_node_count(&self) -> usize {
        4
    }

    fn voltage_source_count(&self) -> usize {
        2
    }

    fn set_voltage_source(&mut self, n: usize, v: i32) {
        if n < 2 {
            self.volt_sources[n] = v;
        }
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(36);
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.motor_center = interp_point(point1, point2, 0.5);
        self.alloc_nodes();
    }

    fn reset(&mut self) {
        let n = self.post_count() + self.internal_node_count();
        for i in 0..n.min(self.base.volts.len()) {
            self.base.volts[i] = 0.0;
        }
        self.base.curcount = 0.0;
        self.ind.reset();
        self.ind_inertia.reset();
        self.coil_current = 0.0;
        self.inertia_current = 0.0;
    }

    fn stamp(&mut self, st: &mut State) {
        // nodes[0]/nodes[1] are the external posts; the rest are internal.
        let n = self.base.nodes.clone();
        // Electrical: inductor, resistor, back-EMF source.
        self.ind.stamp(n[0], n[2], st);
        st.stamp_resistor(n[2], n[3], self.resistance);
        st.stamp_voltage_source_dynamic(n[3], n[1], self.volt_sources[0].max(0) as usize);

        // Mechanical: inertia inductor, friction resistor, torque source.
        self.ind_inertia.stamp(n[4], n[5], st);
        st.stamp_resistor(n[5], 0, self.b);
        st.stamp_voltage_source_dynamic(n[4], 0, self.volt_sources[1].max(0) as usize);
    }

    fn start_iteration(&mut self, st: &mut State) {
        let v = self.base.volts.clone();
        self.ind.start_iteration(v[0] - v[2]);
        self.ind_inertia.start_iteration(v[4] - v[5]);
        self.angle += self.speed * st.time_step;
    }

    fn do_step(&mut self, st: &mut State) {
        let n = self.base.nodes.clone();
        st.update_voltage_source(
            n[4],
            0,
            self.volt_sources[1].max(0) as usize,
            self.coil_current * self.k,
        );
        st.update_voltage_source(
            n[3],
            n[1],
            self.volt_sources[0].max(0) as usize,
            self.inertia_current * self.kb,
        );
        self.ind.do_step(n[0], n[2], st);
        self.ind_inertia.do_step(n[4], n[5], st);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let v = self.base.volts.clone();
        self.coil_current = self.ind.calculate_current(v[0] - v[2]);
        self.inertia_current = self.ind_inertia.calculate_current(v[4] - v[5]);
        self.speed = self.inertia_current;
    }

    fn set_current(&mut self, vn: i32, c: f64) {
        if vn == self.volt_sources[0] {
            self.base.current = c;
        }
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        put(arr, 0, "DC Motor".to_string());
        crate::elm::basic_info(self, arr);
        put(
            arr,
            3,
            format!(
                "speed = {} RPM",
                units::get_unit_text(60.0 * self.speed.abs() / (2.0 * std::f64::consts::PI), "")
            ),
        );
        put(
            arr,
            4,
            format!("L = {}", units::get_unit_text(self.inductance, "H")),
        );
        put(
            arr,
            5,
            format!(
                "R = {}",
                units::get_unit_text(self.resistance, units::OHM_STRING)
            ),
        );
        put(
            arr,
            6,
            format!("P = {}", units::get_unit_text(self.get_power(), "W")),
        );
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let cr = 18i32;
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox_pts(point1, point2, cr as f64);
        self.draw2leads(d, ctx);
        self.do_dots(d, ctx);
        let hl = self.needs_highlight(ctx);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let center = self.motor_center;
        d.set_color(&Color::rgb(165, 165, 165));
        d.fill_oval(center.x - cr, center.y - cr, cr * 2, cr * 2);
        d.set_color(&Color::rgb(10, 10, 10));
        let angle_aux = (self.angle * 300.0).round() / 300.0;
        let r = (cr as f64 / 2.2) as i32;
        d.fill_oval(center.x - r, center.y - r, 2 * r, 2 * r);
        d.set_color(&Color::rgb(10, 10, 10));
        let (lead1, lead2) = (self.base.lead1, self.base.lead2);
        for k in 0..3 {
            let a = angle_aux * self.gear_ratio + k as f64 * std::f64::consts::PI / 3.0;
            let ps1 = Self::interp_point_fix(lead1, lead2, 0.5 + 0.28 * a.cos(), 0.28 * a.sin());
            let ps2 = Self::interp_point_fix(lead1, lead2, 0.5 - 0.28 * a.cos(), -0.28 * a.sin());
            d.set_line_width(6.0);
            d.draw_line(ps1.x, ps1.y, ps2.x, ps2.y);
            d.set_line_width(1.0);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Armature inductance (H)",
                self.inductance,
            )),
            1 => Some(crate::elm::EditInfo::text(
                "Armature Resistance (ohms)",
                self.resistance,
            )),
            2 => Some(crate::elm::EditInfo::text("Torque constant (Nm/A)", self.k)),
            3 => Some(crate::elm::EditInfo::text(
                "Back emf constant (Vs/rad)",
                self.kb,
            )),
            4 => Some(crate::elm::EditInfo::text(
                "Moment of inertia (Kg.m^2",
                self.j,
            )),
            5 => Some(crate::elm::EditInfo::text(
                "Friction coefficient (Nms/rad)",
                self.b,
            )),
            6 => Some(crate::elm::EditInfo::text("Gear Ratio", self.gear_ratio)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if ei.value <= 0.0 {
            return;
        }
        match n {
            0 => {
                self.inductance = ei.value;
                self.ind.setup(
                    self.inductance,
                    self.base.current,
                    crate::elm::passive::CAP_FLAG_BACK_EULER,
                );
            }
            1 => self.resistance = ei.value,
            2 => self.k = ei.value,
            3 => self.kb = ei.value,
            4 => {
                self.j = ei.value;
                self.ind_inertia.setup(
                    self.j,
                    self.inertia_current,
                    crate::elm::passive::CAP_FLAG_BACK_EULER,
                );
            }
            5 => self.b = ei.value,
            6 => self.gear_ratio = ei.value,
            _ => {}
        }
    }
}


// =========================================================================
// Dispatch
// =========================================================================

/// `CirSim.createCe` arms for this family.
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
    grid_size: i32,
) -> Option<Box<dyn Elm>> {
    // Tokens are only consumed inside an arm we have already matched, so an
    // unowned type code leaves `toks` untouched for the next module.
    let e: Box<dyn Elm> = match tint {
        174 => Box::new(PotElm::undump(x1, y1, x2, y2, f, toks, grid_size)?),
        x if x == 'T' as i32 => Box::new(TransformerElm::undump(x1, y1, x2, y2, f, toks)?),
        169 => Box::new(TappedTransformerElm::undump(x1, y1, x2, y2, f, toks)?),
        406 => Box::new(CustomTransformerElm::undump(x1, y1, x2, y2, f, toks)?),
        171 => {
            let mut e = TransLineElm::undump(x1, y1, x2, y2, f, toks)?;
            e.grid_size = grid_size;
            Box::new(e)
        }
        178 => Box::new(RelayElm::undump(x1, y1, x2, y2, f, toks)?),
        415 => Box::new(DCMotorElm::undump(x1, y1, x2, y2, f, toks)?),
        404 => Box::new(FuseElm::undump(x1, y1, x2, y2, f, toks)?),
        187 => Box::new(SparkGapElm::undump(x1, y1, x2, y2, f, toks)?),
        x if x == 'm' as i32 => Box::new(MemristorElm::undump(x1, y1, x2, y2, f, toks)?),
        _ => return None,
    };
    Some(e)
}

/// `CirSim.constructElement` arms for this family.
pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    _models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    let e: Box<dyn Elm> = match name {
        "PotElm" => Box::new(PotElm::new(x1, y1, 16)),
        "TransformerElm" => Box::new(TransformerElm::new(x1, y1)),
        "TappedTransformerElm" => Box::new(TappedTransformerElm::new(x1, y1)),
        "CustomTransformerElm" => Box::new(CustomTransformerElm::new(x1, y1)),
        "TransLineElm" => Box::new(TransLineElm::new(x1, y1)),
        "RelayElm" => Box::new(RelayElm::new(x1, y1)),
        "DCMotorElm" => Box::new(DCMotorElm::new(x1, y1)),
        "FuseElm" => Box::new(FuseElm::new(x1, y1)),
        "SparkGapElm" => Box::new(SparkGapElm::new(x1, y1)),
        "MemristorElm" => Box::new(MemristorElm::new(x1, y1)),
        _ => return None,
    };
    Some(e)
}

/// Does this module build `tint`?
pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

/// Kind for a type code this module owns.
pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    Some(match tint {
        174 => ElmKind::Pot,
        x if x == 'T' as i32 => ElmKind::Transformer,
        169 => ElmKind::TappedTransformer,
        406 => ElmKind::CustomTransformer,
        171 => ElmKind::TransLine,
        178 => ElmKind::Relay,
        415 => ElmKind::DcMotor,
        404 => ElmKind::Fuse,
        187 => ElmKind::SparkGap,
        x if x == 'm' as i32 => ElmKind::Memristor,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, EditInfo, EditWidget};
    use crate::parse::{dump_circuit, read_circuit};
    use crate::sim::Simulator;

    /// Relative comparison, mirroring the integration harness.
    #[track_caller]
    fn assert_close(actual: f64, expected: f64, rel_tol: f64, what: &str) {
        let denom = expected.abs().max(1e-30);
        let err = (actual - expected).abs() / denom;
        assert!(
            err <= rel_tol,
            "{what}: expected {expected} (rel tol {rel_tol}), got {actual}"
        );
    }

    const OPTS: &str = "$ 1 0.000005 10.20027730826997 50 5 50 0.00000000005";

    /// Parse `body`, dump it, parse and dump again; return the stable text.
    ///
    /// The first dump also proves the registry actually built the element: an
    /// unported dump type is skipped silently, which would leave no element
    /// line at all.
    fn assert_idempotent(body: &str) -> String {
        let text = format!("{OPTS}\n{body}\n");
        let mut sim = Simulator::new();
        read_circuit(&mut sim, &text, 0);
        assert_eq!(
            sim.elms.len(),
            1,
            "not exactly one element built from {body}"
        );
        let d1 = dump_circuit(&sim);
        let mut sim2 = Simulator::new();
        read_circuit(&mut sim2, &d1, 0);
        let d2 = dump_circuit(&sim2);
        assert_eq!(d1, d2, "dump not idempotent for {body}");
        assert_eq!(sim2.elms.len(), 1, "second read lost the element: {d1}");
        d1
    }

    /// The single element line of a one-element circuit.
    fn one_line(body: &str) -> String {
        assert_idempotent(body).lines().nth(1).unwrap().to_string()
    }

    /// Apply a text-row edit and return the value the element now reports.
    fn edit_text(e: &mut dyn Elm, n: usize, v: f64) -> f64 {
        let mut st = State::default();
        let mut ei = e.edit_info(n).expect("edit row exists");
        ei.value = v;
        e.set_edit_value(n, &ei, &mut st);
        e.edit_info(n).unwrap().value
    }

    /// Apply a checkbox edit.
    fn edit_check(e: &mut dyn Elm, n: usize, on: bool) {
        let mut st = State::default();
        let mut ei = e.edit_info(n).expect("edit row exists");
        assert_eq!(
            ei.widget,
            EditWidget::Checkbox(!on),
            "row {n} is not a checkbox"
        );
        ei.value = if on { 1.0 } else { 0.0 };
        ei.widget = EditWidget::Checkbox(on);
        e.set_edit_value(n, &ei, &mut st);
    }

    /// Every element of this module, as `(type code, a dump line)`.
    fn all_dump_lines() -> Vec<(i32, String)> {
        vec![
            (174, "174 0 0 64 0 1 1000 0.5 Resistance".to_string()),
            ('T' as i32, "T 0 0 100 0 0 4 1 0 0 0.999".to_string()),
            (169, "169 0 0 64 0 0 4 1 0 0 0 0.99".to_string()),
            (406, "406 0 0 64 0 0 4 0.999 1,1:1 3 0 0 0 ".to_string()),
            (171, "171 0 0 400 0 0 1.0E-8 75 64 0.0".to_string()),
            (
                178,
                "178 0 0 100 0 0 1 0.2 0.01 0.05 1e6 0.02 20".to_string(),
            ),
            (
                415,
                "415 0 0 64 0 0 0.5 1 0.15 0.15 0.02 0.05 1 0".to_string(),
            ),
            (404, "404 0 0 64 0 0 1 1 0 false".to_string()),
            (187, "187 0 0 64 0 0 1000 1e9 20 0.01".to_string()),
            (
                'm' as i32,
                "m 0 0 64 0 0 100 16000 0 1e-7 1e-10 0".to_string(),
            ),
        ]
    }

    #[test]
    fn every_type_is_registered_and_has_idempotent_dumps() {
        for (tint, line) in all_dump_lines() {
            assert!(is_ported(tint), "type {tint} not listed in OWNED_TYPES");
            assert!(
                crate::elm::registry::is_ported(tint),
                "type {tint} not registered"
            );
            let kind = kind_for_type(tint).expect("kind");
            assert_eq!(
                crate::elm::registry::kind_for_type(tint),
                Some(kind),
                "registry disagrees about type {tint}"
            );
            let round = one_line(&line);
            assert!(
                round.starts_with(&line.split(' ').next().unwrap().to_string()),
                "type {tint} round-tripped as {round}"
            );
        }
    }

    #[test]
    fn kinds_hang_off_the_java_superclasses() {
        for kind in [
            ElmKind::Pot,
            ElmKind::Transformer,
            ElmKind::TappedTransformer,
            ElmKind::CustomTransformer,
            ElmKind::TransLine,
            ElmKind::Relay,
            ElmKind::DcMotor,
            ElmKind::Fuse,
            ElmKind::SparkGap,
            ElmKind::Memristor,
        ] {
            assert!(is_a(kind, ElmKind::CircuitElm), "{kind:?}");
        }
        // TimeDelayRelayElm used to be duplicated in this module; it is a
        // `ChipElm` subclass and only the digital module's copy remains, where
        // `is_a(ElmKind::TimeDelayRelay, ElmKind::ChipElm)` is asserted.
        assert!(!is_a(ElmKind::Relay, ElmKind::ChipElm));
        assert!(!is_a(ElmKind::Pot, ElmKind::CapacitorElm));
    }

    // ---- PotElm ------------------------------------------------------

    #[test]
    fn pot_dump_round_trip_keeps_the_slider_text() {
        let line = one_line("174 0 0 64 0 1 2500 0.25 Speed Control");
        assert!(line.contains("Speed Control"), "{line}");
        let e = PotElm::undump(
            0,
            0,
            64,
            0,
            1,
            &mut Tokens::new("2500 0.25 Speed Control"),
            16,
        )
        .unwrap();
        assert_eq!(e.max_resistance, 2500.0);
        assert_eq!(e.position, 0.25);
        assert_eq!(e.slider_text, "Speed Control");
    }

    #[test]
    fn pot_edit_rows_round_trip_with_the_java_indices() {
        let mut e = PotElm::new(0, 0, 16);
        // The Java constructor turns the value display on by default.
        assert_eq!(e.base.flags, POT_FLAG_SHOW_VALUES);
        assert_eq!(edit_text(&mut e, 0, 4700.0), 4700.0);
        // Row 1 is the slider text, which is not numeric.
        let mut st = State::default();
        let mut ei = e.edit_info(1).unwrap();
        ei.text = Some("Gain".to_string());
        e.set_edit_value(1, &ei, &mut st);
        assert_eq!(e.slider_text, "Gain");
        assert_eq!(e.edit_info(1).unwrap().text_value().unwrap(), "Gain");
        edit_check(&mut e, 2, false);
        assert_eq!(e.base.flags & POT_FLAG_SHOW_VALUES, 0);
        edit_check(&mut e, 2, true);
        assert_eq!(e.base.flags & POT_FLAG_SHOW_VALUES, POT_FLAG_SHOW_VALUES);
        // Row 3 is the wiper, appended by this port because the original
        // edited it with a real Scrollbar widget.
        assert_close(edit_text(&mut e, 3, 0.75), 0.75, 1e-12, "wiper");
        assert_close(edit_text(&mut e, 3, 2.0), 1.0, 1e-12, "wiper clamped above");
        assert_close(
            edit_text(&mut e, 3, -1.0),
            0.0,
            1e-12,
            "wiper clamped below",
        );
        assert!(e.edit_info(4).is_none());
    }

    #[test]
    fn pot_stamp_splits_the_track_at_the_wiper() {
        let mut e = PotElm::new(0, 0, 16);
        e.base.nodes = vec![1, 2, 3];
        let mut st = State::default();
        for (pos, r1, r2) in [(0.0, 0.0, 1000.0), (0.25, 250.0, 750.0), (1.0, 1000.0, 0.0)] {
            e.position = pos;
            e.stamp(&mut st);
            assert_close(e.resistance1, r1, 1e-12, "R1");
            assert_close(e.resistance2, r2, 1e-12, "R2");
        }
    }

    #[test]
    fn pot_currents_follow_the_three_posts() {
        let mut e = PotElm::new(0, 0, 16);
        e.resistance1 = 500.0;
        e.resistance2 = 500.0;
        e.base.volts = vec![10.0, 0.0, 5.0];
        let mut st = State::default();
        e.calculate_current(&mut st);
        assert_close(e.current1, 0.01, 1e-12, "top half");
        assert_close(e.current2, -0.01, 1e-12, "bottom half");
        assert_close(e.current3, 0.0, 1e-12, "wiper");
        // KCL: the three post currents sum to zero.
        let sum =
            e.get_current_into_node(0) + e.get_current_into_node(1) + e.get_current_into_node(2);
        assert_close(sum, 0.0, 1e-12, "post currents");
    }

    #[test]
    fn pot_geometry_puts_the_wiper_half_way_along_the_track() {
        let mut e = PotElm::new(0, 0, 16);
        e.base = crate::elm::Base::at_points(0, 0, 64, 0, POT_FLAG_SHOW_VALUES);
        e.set_points();
        assert_eq!(e.base.point2, Point::new(64, 0), "body snapped to the grid");
        assert_eq!(e.posts()[0], Point::new(0, 0));
        assert_eq!(e.posts()[1], Point::new(64, 0));
        // Centred wiper, offset one grid square perpendicular.
        assert_eq!(e.posts()[2], Point::new(32, -16));
    }

    impl PotElm {
        fn posts(&self) -> [Point; 3] {
            [self.post(0), self.post(1), self.post(2)]
        }
    }

    // ---- TransformerElm ----------------------------------------------

    #[test]
    fn transformer_dump_round_trip_includes_both_winding_currents() {
        let line = one_line("T 0 0 100 0 0 4 2 0.5 -0.25 0.999");
        assert!(line.ends_with("4 2 0.5 -0.25 0.999"), "{line}");
        let e = TransformerElm::undump(0, 0, 100, 0, 0, &mut Tokens::new("4 2 0.5 -0.25 0.999"))
            .unwrap();
        assert_eq!(e.inductance, 4.0);
        assert_eq!(e.ratio, 2.0);
        assert_eq!(e.current, [0.5, -0.25]);
    }

    #[test]
    fn transformer_edit_rows_round_trip_and_hold_their_bounds() {
        let mut e = TransformerElm::new(0, 0);
        assert_eq!(edit_text(&mut e, 0, 2.0), 2.0);
        assert_eq!(
            edit_text(&mut e, 0, -1.0),
            2.0,
            "inductance must stay positive"
        );
        assert_eq!(edit_text(&mut e, 1, 5.0), 5.0);
        assert_eq!(edit_text(&mut e, 1, -2.0), 5.0, "ratio must stay positive");
        assert_eq!(edit_text(&mut e, 2, 0.5), 0.5);
        assert_eq!(edit_text(&mut e, 2, 1.0), 0.5, "coupling must be < 1");
        assert_eq!(edit_text(&mut e, 2, 0.0), 0.5, "coupling must be > 0");

        assert!(e.is_trapezoidal());
        edit_check(&mut e, 3, false);
        assert!(!e.is_trapezoidal());
        edit_check(&mut e, 3, true);
        assert!(e.is_trapezoidal());

        assert_eq!(e.polarity, 1);
        edit_check(&mut e, 4, true);
        assert_eq!(e.polarity, -1);
        assert_eq!(
            e.base.flags & TRANSFORMER_FLAG_REVERSE,
            TRANSFORMER_FLAG_REVERSE
        );
        assert!(e.dots.is_some(), "reversed polarity marks the dots");
        edit_check(&mut e, 4, false);
        assert_eq!(e.polarity, 1);
        assert!(e.dots.is_none());
        assert!(e.edit_info(5).is_none());
    }

    #[test]
    fn transformer_geometry_spreads_four_posts_over_a_horizontal_body() {
        let mut e = TransformerElm::new(0, 0);
        e.base = crate::elm::Base::at_points(0, 0, 100, 0, 0);
        e.set_points();
        assert_eq!(e.post(0), Point::new(0, 0));
        assert_eq!(e.post(1), Point::new(100, 0));
        assert_eq!(e.post(2), Point::new(0, 32));
        assert_eq!(e.post(3), Point::new(100, 32));
        // Winding 1 connects 0-2 and winding 2 connects 1-3; nothing else.
        assert!(e.connection(0, 2) && e.connection(2, 0));
        assert!(e.connection(1, 3));
        assert!(!e.connection(0, 1));
        assert!(!e.connection(0, 3));
        // Per-post currents: two windings, opposite ends.
        e.current = [2.0, 3.0];
        assert_eq!(e.get_current_into_node(0), -2.0);
        assert_eq!(e.get_current_into_node(2), 2.0);
        assert_eq!(e.get_current_into_node(1), -3.0);
        assert_eq!(e.get_current_into_node(3), 3.0);
    }

    #[test]
    fn transformer_stamp_uses_the_turns_ratio_for_the_second_winding() {
        let mut e = TransformerElm::new(0, 0);
        e.base.nodes = vec![1, 2, 3, 4];
        e.inductance = 4.0;
        e.ratio = 2.0;
        e.coupling_coef = 0.999;
        let mut st = State {
            matrix: Matrix::new(4),
            matrix_size: 4,
            right_side: vec![0.0; 4],
            row_info: vec![crate::sim::RowInfo::default(); 4],
            time_step: 1e-5,
            ..State::default()
        };
        e.stamp(&mut st);
        // a1 is the primary's self conductance (l2*deti*ts) and a4 the
        // secondary's (l1*deti*ts), so with l2 = l1*ratio^2 their ratio is
        // ratio^2.
        assert_close(e.a[0] / e.a[3], 4.0, 1e-9, "a1/a4 = ratio^2");
        assert!(e.a[1] < 0.0 && e.a[2] < 0.0, "mutual terms are negative");
    }

    // ---- TappedTransformerElm ----------------------------------------

    #[test]
    fn tapped_transformer_dump_round_trip_keeps_all_four_currents() {
        let line = one_line("169 0 0 64 0 0 4 1 0.1 0.2 0.3 0.99");
        assert!(line.ends_with("4 1 0.1 0.2 0.3 0.99"), "{line}");
    }

    #[test]
    fn tapped_transformer_reads_old_files_without_the_last_two_fields() {
        // Files written before the tap current existed stop after current[1].
        let e = TappedTransformerElm::undump(0, 0, 64, 0, 0, &mut Tokens::new("0.1 1.0 0.36 -0.1"))
            .unwrap();
        assert_eq!(e.inductance, 0.1);
        assert_eq!(e.current[2], 0.0);
        assert_eq!(e.coupling_coef, 0.99);
    }

    #[test]
    fn tapped_transformer_tap_current_is_the_difference_of_the_halves() {
        let mut e = TappedTransformerElm::new(0, 0);
        e.current = [0.0; 4];
        e.cur_source_value = [1.0, 2.0, 3.0];
        e.a = [0.0; 9];
        e.base.volts = vec![0.0; 5];
        let mut st = State::default();
        e.calculate_current(&mut st);
        assert_eq!(e.current[0], 1.0);
        assert_eq!(e.current[1], 2.0);
        assert_eq!(e.current[2], 3.0);
        assert_eq!(e.current[3], -1.0, "tap current = i1 - i2");
        // Every post's current sums to zero for a floating secondary.
        let sum: f64 = (0..5).map(|n| e.get_current_into_node(n)).sum();
        assert_close(sum, 0.0, 1e-12, "post currents");
    }

    #[test]
    fn tapped_transformer_edit_rows_and_bounds() {
        let mut e = TappedTransformerElm::new(0, 0);
        assert_eq!(edit_text(&mut e, 0, 3.0), 3.0);
        assert_eq!(edit_text(&mut e, 0, 0.0), 3.0);
        assert_eq!(edit_text(&mut e, 1, 4.0), 4.0);
        assert_eq!(edit_text(&mut e, 2, 0.9), 0.9);
        assert_eq!(edit_text(&mut e, 2, 1.5), 0.9);
        assert!(e.is_trapezoidal());
        edit_check(&mut e, 3, false);
        assert!(!e.is_trapezoidal());
        assert!(e.edit_info(4).is_none());
    }

    // ---- CustomTransformerElm ----------------------------------------

    #[test]
    fn custom_transformer_parses_the_description_grammar() {
        let mut e = CustomTransformerElm::new(0, 0);
        assert!(e.parse_description("1:1"));
        assert_eq!((e.coil_count, e.node_count, e.primary_coils), (2, 4, 1));

        assert!(e.parse_description("1,1:1"));
        assert_eq!((e.coil_count, e.node_count, e.primary_coils), (3, 6, 2));

        // A tap joins two coils into one node.
        assert!(e.parse_description("1+1:1"));
        assert_eq!((e.coil_count, e.node_count, e.primary_coils), (3, 5, 2));

        // Negative turns reverse the polarity and need dots.
        assert!(e.parse_description("-1:1"));
        assert_eq!(e.coil_polarities[0], -1.0);
        assert!(e.need_dots);

        // Errors.
        assert!(!e.parse_description("1:1:1"), "two secondaries");
        assert!(!e.parse_description("1;1"), "bad separator");
        assert!(!e.parse_description("0:1"), "zero turns");
        assert!(!e.parse_description(""), "empty");
    }

    #[test]
    fn custom_transformer_scales_its_coils_with_the_base_inductance() {
        let mut e = CustomTransformerElm::new(0, 0);
        e.parse_description("1,2:3");
        // coil inductances are turns^2 * base
        assert_close(e.coil_inductances[0], 1.0 * e.inductance, 1e-12, "1 turn");
        assert_close(e.coil_inductances[1], 4.0 * e.inductance, 1e-12, "2 turns");
        assert_close(e.coil_inductances[2], 9.0 * e.inductance, 1e-12, "3 turns");
        let ratios: Vec<f64> = e
            .coil_inductances
            .iter()
            .map(|l| l / e.inductance)
            .collect();
        // Changing the base inductance rescales them all, preserving the
        // turns ratios between windings.
        e.inductance = 10.0;
        e.parse_description("1,2:3");
        for (i, l) in e.coil_inductances.iter().enumerate() {
            assert_close(l / e.inductance, ratios[i], 1e-12, "turns ratio preserved");
        }
        assert_close(e.coil_inductances[2], 90.0, 1e-12, "9 turns at L = 10");
    }

    #[test]
    fn custom_transformer_dump_round_trip_escapes_the_description() {
        let line = one_line("406 0 0 64 0 0 4 0.999 1,1:1 3 0 0 0 ");
        // The dump ends with one current per coil.
        assert!(line.contains("1,1:1"), "{line}");
        // Six base fields, four description fields, one current per coil.
        let d = CustomTransformerElm::new(0, 0);
        assert_eq!(d.dump().split_whitespace().count(), 6 + 4 + 3);
    }

    #[test]
    fn custom_transformer_rejects_a_bad_description_without_losing_state() {
        let mut e = CustomTransformerElm::new(0, 0);
        assert!(e.parse_description("1:1"));
        let before = e.dump();
        assert!(!e.parse_description("1:bogus"));
        assert_eq!(
            e.dump(),
            before,
            "a rejected description must not change the element"
        );
    }

    #[test]
    fn custom_transformer_post_count_follows_the_description() {
        let mut e = CustomTransformerElm::new(0, 0);
        e.parse_description("1:1");
        assert_eq!(e.post_count(), 4);
        e.parse_description("1,1:1");
        assert_eq!(e.post_count(), 6);
        // Two taps: five coils over eight nodes (each + merges a node).
        e.parse_description("1+1+1:1,1");
        assert_eq!(e.post_count(), 8);
    }

    #[test]
    fn custom_transformer_currents_sum_to_zero_at_every_node() {
        let mut e = CustomTransformerElm::new(0, 0);
        e.parse_description("1+1:1");
        e.node_currents = vec![1.0; e.node_count];
        let sum: f64 = (0..e.node_count).map(|n| e.get_current_into_node(n)).sum();
        assert_close(sum, -e.node_currents.iter().sum::<f64>(), 1e-12, "negated");
    }

    // ---- TransLineElm ------------------------------------------------

    #[test]
    fn transline_dump_round_trip_keeps_the_unused_loss_field() {
        let line = one_line("171 0 0 400 0 0 1.0E-8 75 64 0.0");
        assert!(line.ends_with("75 64 0"), "{line}");
    }

    #[test]
    fn transline_delay_buffer_sizes_itself_from_the_timestep() {
        let mut e = TransLineElm::new(0, 0);
        e.delay = 1e-8;
        e.delay_is_default = false;
        e.configure(5e-12);
        assert_eq!(e.len_steps, 2000);
        assert_eq!(e.voltage_l.len(), 2000);
        assert_eq!(e.voltage_r.len(), 2000);
        // A short line than one timestep reports failure rather than dividing
        // by zero.
        e.delay = 1e-15;
        e.configure(5e-12);
        assert_eq!(e.len_steps, 0);
        assert!(!e.buffers_ok());
    }

    #[test]
    fn transline_default_delay_tracks_the_timestep() {
        let mut e = TransLineElm::new(0, 0);
        assert!(e.delay_is_default);
        e.configure(1e-6);
        assert_close(e.delay, 1000.0 * 1e-6, 1e-12, "1000 steps of delay");
        assert!(!e.delay_is_default);
    }

    #[test]
    fn transline_posts_and_currents_match_the_java_layout() {
        let mut e = TransLineElm::new(0, 0);
        e.base = crate::elm::Base::at_points(0, 0, 400, 0, 0);
        e.width = 64;
        e.set_points();
        assert_eq!(e.post(0), Point::new(0, 64));
        assert_eq!(e.post(1), Point::new(400, 64));
        assert_eq!(e.post(2), Point::new(0, 0));
        assert_eq!(e.post(3), Point::new(400, 0));
        assert_eq!(e.post_count(), 4);
        assert_eq!(e.internal_node_count(), 2);
        assert_eq!(e.voltage_source_count(), 2);

        e.set_voltage_source(0, 7);
        e.set_voltage_source(1, 8);
        e.set_current(7, 0.5);
        e.set_current(8, -0.25);
        assert_eq!(e.current1, 0.5);
        assert_eq!(e.current2, -0.25);
        // Post 0 pushes current1 in, post 3 pushes current2 out, and so on.
        assert_eq!(e.get_current_into_node(0), 0.5);
        assert_eq!(e.get_current_into_node(2), -0.5);
        assert_eq!(e.get_current_into_node(1), -0.25);
        assert_eq!(e.get_current_into_node(3), 0.25);
        // The line never claims its posts are connected to each other.
        assert!(!e.connection(0, 2));
        assert!(!e.connection(2, 3));
    }

    #[test]
    fn transline_edit_rows_round_trip() {
        let mut e = TransLineElm::new(0, 0);
        assert_eq!(edit_text(&mut e, 0, 2e-8), 2e-8);
        assert_eq!(edit_text(&mut e, 1, 300.0), 300.0);
        assert_eq!(edit_text(&mut e, 0, -1.0), 2e-8, "delay must stay positive");
        assert_eq!(
            edit_text(&mut e, 1, 0.0),
            300.0,
            "impedance must stay positive"
        );
        assert!(e.edit_info(2).is_none());
    }

    // ---- RelayElm ----------------------------------------------------

    #[test]
    fn relay_dump_round_trip_keeps_the_pole_count() {
        let line = one_line("178 0 0 100 0 0 3 0.2 0.01 0.05 1e6 0.02 20");
        assert!(line.contains(" 3 0.2 0.01 0.05 1000000 0.02 20"), "{line}");
    }

    #[test]
    fn relay_post_layout_follows_the_pole_count() {
        let mut e = RelayElm::new(0, 0);
        assert_eq!(e.post_count(), 5, "2 + 3 poles");
        assert_eq!(e.internal_node_count(), 1);
        assert_eq!(e.n_coil1(), 3);
        assert_eq!(e.n_coil2(), 4);
        assert_eq!(e.n_coil3(), 5);
        e.set_edit_value(
            4,
            &EditInfo::text("Number of Poles", 3.0).with_dimensionless(true),
            &mut State::default(),
        );
        assert_eq!(e.pole_count, 3);
        assert_eq!(e.post_count(), 11);
        assert_eq!(e.n_coil1(), 9);
        assert_eq!(e.switch_current.len(), 3);
    }

    #[test]
    fn relay_armature_position_follows_the_coil_current() {
        let mut e = RelayElm::new(0, 0);
        e.on_current = 0.02;
        let mut st = State::default();
        // d_position = (i*sqrt(2.3)/onCurrent)^2 - 1.3, clamped to 0..1, and
        // the integer position is 0 below 0.1, 1 above 0.9, else 2.
        for (i, expect) in [
            (0.0, 0),
            (0.01, 0),
            (0.016, 2),
            (0.019, 2),
            (0.02, 1),
            (0.5, 1),
        ] {
            e.coil_current = i;
            e.base.volts = vec![0.0; 6];
            e.start_iteration(&mut st);
            assert_eq!(e.i_position, expect, "coil current {i}");
        }
    }

    #[test]
    fn relay_contact_currents_are_per_pole() {
        let mut e = RelayElm::new(0, 0);
        e.i_position = 1;
        e.r_on = 0.05;
        e.switch_current = vec![0.0; 1];
        e.r_off = 1e6;
        e.coil_current = 0.0;
        e.base.volts = vec![0.0; 6];
        e.base.volts[0] = 5.0; // common
        e.base.volts[2] = 0.0; // throw 2
        e.calculate_current(&mut st_default());
        assert_close(e.switch_current[0], 100.0, 1e-9, "5 V across 0.05 ohm");
        assert_eq!(e.get_current_into_node(0), -100.0);
        assert_eq!(e.get_current_into_node(2), 100.0, "throw 2 carries it");
        assert_eq!(
            e.get_current_into_node(1),
            0.0,
            "the open throw carries none"
        );
    }

    fn st_default() -> State {
        State::default()
    }

    #[test]
    fn relay_edit_rows_round_trip_with_bounds() {
        let mut e = RelayElm::new(0, 0);
        assert_eq!(edit_text(&mut e, 0, 0.5), 0.5);
        assert_eq!(edit_text(&mut e, 1, 1.0), 1.0);
        assert_eq!(edit_text(&mut e, 2, 2e6), 2e6);
        assert_eq!(edit_text(&mut e, 3, 0.05), 0.05);
        assert_eq!(edit_text(&mut e, 5, 40.0), 40.0);
        assert_eq!(
            edit_text(&mut e, 3, -1.0),
            0.05,
            "on current must stay positive"
        );
        assert_eq!(edit_text(&mut e, 4, 0.0), 1.0, "pole count must be >= 1");
        edit_check(&mut e, 6, true);
        assert_eq!(e.base.flags & RELAY_FLAG_SWAP_COIL, RELAY_FLAG_SWAP_COIL);
        edit_check(&mut e, 6, false);
        assert_eq!(e.base.flags & RELAY_FLAG_SWAP_COIL, 0);
        assert!(e.edit_info(7).is_none());
    }

    // ---- DCMotorElm --------------------------------------------------

    #[test]
    fn dc_motor_dump_round_trip_and_node_counts() {
        let line = one_line("415 0 0 64 0 0 0.5 1 0.15 0.15 0.02 0.05 1 0");
        assert!(line.ends_with("0.5 1 0.15 0.15 0.02 0.05 1 0"), "{line}");
        let e = DCMotorElm::new(0, 0);
        assert_eq!(e.post_count(), 2);
        assert_eq!(e.internal_node_count(), 4);
        assert_eq!(e.voltage_source_count(), 2);
    }

    #[test]
    fn dc_motor_voltage_source_slots_are_kept_separately() {
        let mut e = DCMotorElm::new(0, 0);
        e.set_voltage_source(0, 3);
        e.set_voltage_source(1, 4);
        assert_eq!(e.volt_sources, [3, 4]);
        e.set_current(3, 1.5);
        assert_eq!(e.get_current(), 1.5, "back-emf branch current");
        e.set_current(4, 9.0);
        assert_eq!(
            e.get_current(),
            1.5,
            "the torque source does not overwrite it"
        );
        e.set_voltage_source(5, 9);
        assert_eq!(e.volt_sources, [3, 4], "out-of-range slot is ignored");
    }

    #[test]
    fn dc_motor_edit_rows_round_trip() {
        let mut e = DCMotorElm::new(0, 0);
        for (n, v) in [
            (0, 0.01),
            (1, 2.0),
            (2, 0.2),
            (3, 0.3),
            (4, 0.05),
            (5, 0.1),
            (6, 2.0),
        ] {
            assert_close(edit_text(&mut e, n, v), v, 1e-12, "row");
        }
        // Every row is guarded against non-positive values.
        let before = e.dump();
        for n in 0..7 {
            edit_text(&mut e, n, 0.0);
        }
        assert_eq!(e.dump(), before, "zero is rejected everywhere");
        assert!(e.edit_info(7).is_none());
    }

    // ---- FuseElm -----------------------------------------------------

    #[test]
    fn fuse_dump_round_trip_keeps_heat_and_blown_state() {
        let line = one_line("404 0 0 64 0 0 1 1 0.25 true");
        assert!(line.ends_with("1 1 0.25 true"), "{line}");
        assert_eq!(line, "404 0 0 64 0 0 1 1 0.25 true");
    }

    #[test]
    fn fuse_accumulates_i2t_and_blows() {
        let mut e = FuseElm::new(0, 0);
        e.i2t = 1.0;
        e.resistance = 1.0;
        let mut st = State {
            time_step: 1e-3,
            ..State::default()
        };
        // Below the sqrt(i2t/3) = 0.577 A threshold the heat never accumulates.
        e.base.current = 0.5;
        for _ in 0..100 {
            e.start_iteration(&mut st);
        }
        assert!(!e.blown);
        assert_close(e.heat, 0.0, 1e-12, "heat stays at zero");
        // At 2 A the accumulator gains (4 - 1/3) per second, so it blows after
        // i2t / (4 - 1/3) = 0.273 s.
        e.base.current = 2.0;
        let mut steps = 0;
        while !e.blown && steps < 10_000 {
            e.start_iteration(&mut st);
            steps += 1;
        }
        assert!(e.blown);
        assert_eq!(steps, 273, "0.273 s of 1 ms steps");
        // The blown resistance is 1e9, so the current collapses.
        e.base.volts = vec![10.0, 0.0];
        e.calculate_current(&mut st);
        assert_close(e.get_current().abs(), 1e-8, 1e-3, "open circuit");
        e.reset();
        assert!(!e.blown);
        assert_eq!(e.heat, 0.0);
    }

    #[test]
    fn fuse_edit_rows_round_trip() {
        let mut e = FuseElm::new(0, 0);
        assert_eq!(edit_text(&mut e, 0, 10.0), 10.0);
        assert_eq!(edit_text(&mut e, 1, 0.5), 0.5);
        assert_eq!(edit_text(&mut e, 0, 0.0), 10.0, "i2t must stay positive");
        assert_eq!(
            edit_text(&mut e, 1, -1.0),
            0.5,
            "resistance must stay positive"
        );
        assert!(e.edit_info(2).is_none());
    }

    // ---- SparkGapElm -------------------------------------------------

    #[test]
    fn spark_gap_dump_round_trip() {
        let line = one_line("187 0 0 64 0 0 1000 1e9 20 0.01");
        assert!(line.ends_with("1000 1000000000 20 0.01"), "{line}");
    }

    #[test]
    fn spark_gap_fires_and_latches_on_voltage_and_current() {
        let mut e = SparkGapElm::new(0, 0);
        e.base.nodes = vec![1, 2];
        e.breakdown = 20.0;
        e.hold_current = 0.01;
        e.on_resistance = 1000.0;
        e.off_resistance = 1e9;
        let mut st = State::default();
        e.do_step(&mut st);
        assert_eq!(e.resistance, 1e9, "starts off");

        // Below breakdown it stays off.
        e.base.volts = vec![10.0, 0.0];
        e.base.current = 0.0;
        e.start_iteration(&mut st);
        assert!(!e.state);

        // Above breakdown it fires, and stays on while the current holds.
        e.base.volts = vec![30.0, 0.0];
        e.start_iteration(&mut st);
        assert!(e.state);
        e.do_step(&mut st);
        assert_eq!(e.resistance, 1000.0, "on resistance");
        e.base.current = 0.015;
        e.base.volts = vec![15.0, 0.0];
        e.start_iteration(&mut st);
        assert!(e.state, "latching: 15 mA is above the 10 mA hold");

        // Below the holding current, with the voltage also below breakdown,
        // it quenches.
        e.base.current = 0.005;
        e.base.volts = vec![5.0, 0.0];
        e.start_iteration(&mut st);
        assert!(!e.state);
        e.reset();
        assert!(!e.state);
    }

    #[test]
    fn spark_gap_edit_rows_round_trip() {
        let mut e = SparkGapElm::new(0, 0);
        assert_eq!(edit_text(&mut e, 0, 500.0), 500.0);
        assert_eq!(edit_text(&mut e, 1, 1e8), 1e8);
        assert_eq!(edit_text(&mut e, 2, 50.0), 50.0);
        assert_eq!(edit_text(&mut e, 3, 0.5), 0.5);
        let before = e.dump();
        for n in 0..4 {
            edit_text(&mut e, n, 0.0);
        }
        assert_eq!(e.dump(), before, "zero is rejected everywhere");
        assert!(e.edit_info(4).is_none());
    }

    // ---- MemristorElm ------------------------------------------------

    #[test]
    fn memristor_dump_round_trip_includes_the_optional_current() {
        let line = one_line("m 0 0 64 0 0 100 16000 0 1e-7 1e-10 0");
        assert!(
            line.ends_with("100 16000 0 0.0000001 0.0000000001 0"),
            "{line}"
        );
        // The trailing current was added later and may be absent.
        let e = MemristorElm::undump(0, 0, 64, 0, 0, &mut Tokens::new("100 16000 0 1e-7 1e-10"))
            .unwrap();
        assert_eq!(e.base.current, 0.0);
        assert_eq!(e.total_width, 1e-7);
    }

    #[test]
    fn memristor_doped_width_moves_with_charge_and_is_clamped() {
        let mut e = MemristorElm::new(0, 0);
        e.total_width = 1e-7;
        e.mobility = 1e-10;
        e.r_on = 100.0;
        e.r_off = 16000.0;
        let mut st = State {
            time_step: 1e-3,
            ..State::default()
        };
        e.base.current = 1e-4;
        e.start_iteration(&mut st);
        let drift = 1e-3 * 1e-10 * 100.0 * 1e-4 / 1e-7;
        assert_close(e.dope_width, drift, 1e-9, "drift");
        // The resistance is derived from the doped width the step started
        // with, so the first step still reports the undoped value.
        assert_close(e.resistance, e.r_off, 1e-9, "R lags one step");
        e.start_iteration(&mut st);
        assert_close(
            e.resistance,
            e.r_on * (drift / e.total_width) + e.r_off * (1.0 - drift / e.total_width),
            1e-9,
            "R interpolates",
        );

        // Saturates at the total width and never goes below zero.
        for _ in 0..1000 {
            e.start_iteration(&mut st);
        }
        assert_eq!(e.dope_width, e.total_width);
        assert_close(e.resistance, e.r_on, 1e-9, "fully doped");
        e.base.current = -1e-4;
        for _ in 0..1000 {
            e.start_iteration(&mut st);
        }
        assert_eq!(e.dope_width, 0.0);
        assert_close(e.resistance, e.r_off, 1e-9, "fully undoped");
    }

    #[test]
    fn memristor_scope_reports_resistance() {
        let e = MemristorElm::new(0, 0);
        assert!(e.can_show_value_in_scope(VAL_R));
        assert_eq!(e.get_scope_value(VAL_R), e.resistance);
        assert_eq!(e.get_scope_units(VAL_R), crate::scope::UNITS_OHMS);
        assert!(!e.can_show_value_in_scope(crate::scope::VAL_CURRENT));
    }

    #[test]
    fn memristor_edit_rows_round_trip() {
        let mut e = MemristorElm::new(0, 0);
        assert_eq!(edit_text(&mut e, 0, 50.0), 50.0);
        assert_eq!(edit_text(&mut e, 1, 20000.0), 20000.0);
        assert_close(edit_text(&mut e, 2, 50.0), 50.0, 1e-9, "doped width in nm");
        assert_close(e.dope_width, 50e-9, 1e-14, "stored in metres");
        assert_close(
            edit_text(&mut e, 3, 200.0),
            200.0,
            1e-9,
            "total width in nm",
        );
        assert_close(edit_text(&mut e, 4, 2.0), 2.0, 1e-9, "mobility in um^2/sV");
        assert_close(e.mobility, 2e-12, 1e-14, "stored in SI");
        assert!(e.edit_info(5).is_none());
    }

    #[test]
    fn memristor_reset_clears_the_doped_region_only() {
        let mut e = MemristorElm::new(0, 0);
        e.dope_width = 5e-8;
        e.base.current = 1.0;
        e.reset();
        assert_eq!(
            e.dope_width, 0.0,
            "the memristor's state is the doped width"
        );
        assert_eq!(e.base.current, 1.0, "the original leaves the current alone");
    }
}

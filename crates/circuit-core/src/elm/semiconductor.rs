// SPDX-License-Identifier: GPL-2.0-or-later
//! Diodes, transistors and MOSFETs — a port of CircuitJS1's `Diode`,
//! `DiodeElm`, `ZenerElm`, `LEDElm`, `TransistorElm`, `MosfetElm` and the
//! N/P subclasses (Copyright (C) Paul Falstad and Iain Sharp).
//!
//! The diode is the reference implementation of the non-linear protocol:
//! Newton limiting against `vcrit`, plus gmin stepping once the iteration
//! count climbs. The constants and branch conditions are transcribed exactly.

use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{draw_thick_circle, draw_thick_line, Elm, ElmKind};
use crate::geom::{interp_point, interp_point2, Point};
use crate::models::{DiodeModel, ModelStore, TransistorModel, VT};
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

/// `Diode.java` — the embedded P-N junction model.
pub struct Diode {
    pub nodes: [i32; 2],
    pub leakage: f64,
    pub zvoltage: f64,
    pub vscale: f64,
    pub vdcoef: f64,
    pub zoffset: f64,
    pub vcrit: f64,
    pub vzcrit: f64,
    pub lastvoltdiff: f64,
}

/// `Diode.vzcoef`.
pub const VZCOEF: f64 = 1.0 / VT;

impl Diode {
    pub fn new() -> Self {
        Diode {
            nodes: [0, 0],
            leakage: 0.0,
            zvoltage: 0.0,
            vscale: 0.0,
            vdcoef: 0.0,
            zoffset: 0.0,
            vcrit: 0.0,
            vzcrit: 0.0,
            lastvoltdiff: 0.0,
        }
    }

    /// `Diode.setup(model)`.
    pub fn setup(&mut self, model: &DiodeModel) {
        self.leakage = model.saturation_current;
        self.zvoltage = model.breakdown_voltage;
        self.vscale = model.vscale;
        self.vdcoef = model.vdcoef;

        // Critical voltage for limiting; current is vscale/sqrt(2) here.
        self.vcrit = self.vscale * (self.vscale / (2.0f64.sqrt() * self.leakage)).ln();
        // Translated, *positive* critical voltage for limiting in the Zener
        // breakdown region.
        self.vzcrit = VT * (VT / (2.0f64.sqrt() * self.leakage)).ln();
        if self.zvoltage == 0.0 {
            self.zoffset = 0.0;
        } else {
            // Offset which gives 5 mA at zvoltage.
            let i = -0.005;
            self.zoffset = self.zvoltage - (-(1.0 + i / self.leakage)).ln() / VZCOEF;
        }
    }

    pub fn reset(&mut self) {
        self.lastvoltdiff = 0.0;
    }

    /// `Diode.limitStep(vnew, vold)`.
    pub fn limit_step(&mut self, vnew: f64, vold: f64, st: &mut State) -> f64 {
        let mut vnew = vnew;
        if vnew > self.vcrit && (vnew - vold).abs() > self.vscale + self.vscale {
            if vold > 0.0 {
                let arg = 1.0 + (vnew - vold) / self.vscale;
                if arg > 0.0 {
                    // Adjust vnew so the current matches the linearised model
                    // from the previous iteration.
                    vnew = vold + self.vscale * arg.ln();
                } else {
                    vnew = self.vcrit;
                }
            } else {
                vnew = self.vscale * (vnew / self.vscale).ln();
            }
            st.converged = false;
        } else if vnew < 0.0 && self.zoffset != 0.0 {
            // Zener breakdown: same logic on translated voltages, with the
            // steeper Zener exponential.
            let vold_t = -vold - self.zoffset;
            let mut vn = -vnew - self.zoffset;
            if vn > self.vzcrit && (vn - vold_t).abs() > VT + VT {
                if vold_t > 0.0 {
                    let arg = 1.0 + (vn - vold_t) / VT;
                    if arg > 0.0 {
                        vn = vold_t + VT * arg.ln();
                    } else {
                        vn = self.vzcrit;
                    }
                } else {
                    vn = VT * (vn / VT).ln();
                }
                st.converged = false;
            }
            vnew = -(vn + self.zoffset);
        }
        vnew
    }

    pub fn stamp(&mut self, n0: i32, n1: i32, st: &mut State) {
        self.nodes = [n0, n1];
        st.stamp_non_linear(n0);
        st.stamp_non_linear(n1);
    }

    /// `Diode.doStep(voltdiff)`.
    pub fn do_step(&mut self, voltdiff: f64, st: &mut State) {
        let (n0, n1) = (self.nodes[0], self.nodes[1]);
        // Used to have .1 here, but .01 was needed for peak detectors.
        if (voltdiff - self.lastvoltdiff).abs() > 0.01 {
            st.converged = false;
        }
        let voltdiff = self.limit_step(voltdiff, self.lastvoltdiff, st);
        self.lastvoltdiff = voltdiff;

        // A tiny conductance in parallel with each P-N junction avoids a
        // singular matrix.
        let mut gmin = self.leakage * 0.01;
        if st.sub_iterations > 100 {
            // If we have trouble converging, increase the conductance for each
            // iteration.
            gmin = (-9.0 * 10f64.ln() * (1.0 - st.sub_iterations as f64 / 3000.0)).exp();
            if gmin > 0.1 {
                gmin = 0.1;
            }
        }

        if voltdiff >= 0.0 || self.zvoltage == 0.0 {
            // Regular diode or forward-biased zener.
            let eval = (voltdiff * self.vdcoef).exp();
            let geq = self.vdcoef * self.leakage * eval + gmin;
            let nc = (eval - 1.0) * self.leakage - geq * voltdiff;
            st.stamp_conductance(n0, n1, geq);
            st.stamp_current_source(n0, n1, nc);
        } else {
            // Zener diode: mimic the breakdown curve with the translated
            // Shockley exponential.
            let geq = self.leakage
                * (self.vdcoef * (voltdiff * self.vdcoef).exp()
                    + VZCOEF * ((-voltdiff - self.zoffset) * VZCOEF).exp())
                + gmin;
            let nc = self.leakage
                * ((voltdiff * self.vdcoef).exp()
                    - ((-voltdiff - self.zoffset) * VZCOEF).exp()
                    - 1.0)
                + geq * (-voltdiff);
            st.stamp_conductance(n0, n1, geq);
            st.stamp_current_source(n0, n1, nc);
        }
    }

    pub fn calculate_current(&self, voltdiff: f64) -> f64 {
        if voltdiff >= 0.0 || self.zvoltage == 0.0 {
            return self.leakage * ((voltdiff * self.vdcoef).exp() - 1.0);
        }
        self.leakage
            * ((voltdiff * self.vdcoef).exp() - ((-voltdiff - self.zoffset) * VZCOEF).exp() - 1.0)
    }
}

impl Default for Diode {
    fn default() -> Self {
        Diode::new()
    }
}

const DIODE_FLAG_FWDROP: i32 = 1;
const DIODE_FLAG_MODEL: i32 = 2;
/// `DiodeElm.defaultdrop`.
pub const DEFAULT_DROP: f64 = 0.805904783;

/// `DiodeElm`.
pub struct DiodeElm {
    pub base: crate::elm::Base,
    pub diode: Diode,
    pub model_name: String,
    pub model: DiodeModel,
    pub has_resistance: bool,
    pub diode_end_node: usize,
    pub default_model_name: String,
}

impl DiodeElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore, default_model_name: &str) -> Self {
        let model = models.diode_with_name_or_copy(default_model_name, None);
        let mut e = DiodeElm {
            base: crate::elm::Base::at(x, y),
            diode: Diode::new(),
            model_name: model.name.clone(),
            model,
            has_resistance: false,
            diode_end_node: 1,
            default_model_name: default_model_name.to_string(),
        };
        e.setup(models);
        e
    }

    /// Shared body of the `DiodeElm` undump; `zener` mirrors the `ZenerElm`
    /// subclass, whose legacy format appends a Zener voltage.
    #[allow(clippy::too_many_arguments)]
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
        default_model_name: &str,
        legacy_zener: bool,
    ) -> Option<Self> {
        let mut model = models.get_default_diode();
        let mut model_name;
        if f & DIODE_FLAG_MODEL != 0 {
            model_name = crate::models::unescape(&toks.next()?);
        } else {
            let mut fwdrop = DEFAULT_DROP;
            let mut zvoltage = 0.0;
            if f & DIODE_FLAG_FWDROP != 0 {
                fwdrop = toks.next_f64().unwrap_or(DEFAULT_DROP);
            }
            model = models.diode_with_parameters(fwdrop, zvoltage);
            model_name = model.name.clone();
            if legacy_zener {
                zvoltage = toks.next_f64().unwrap_or(0.0);
                model = models.diode_with_parameters(model.fwdrop, zvoltage);
                model_name = model.name.clone();
            }
        }
        let mut e = DiodeElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            diode: Diode::new(),
            model_name: std::mem::take(&mut model_name),
            model,
            has_resistance: false,
            diode_end_node: 1,
            default_model_name: default_model_name.to_string(),
        };
        e.setup(models);
        Some(e)
    }

    /// `DiodeElm.setup()`.
    pub fn setup(&mut self, models: &mut ModelStore) {
        let old = self.model.clone();
        self.model = models.diode_with_name_or_copy(&self.model_name, Some(&old));
        self.model_name = self.model.name.clone();
        self.diode.setup(&self.model);
        self.has_resistance = self.model.series_resistance > 0.0;
        self.diode_end_node = if self.has_resistance { 2 } else { 1 };
        self.alloc_nodes();
    }

    /// The dump body, parameterised by the subclass's `getDumpType()`.
    pub fn dump_with_type(&self, t: i32) -> String {
        let ts = if t < 127 {
            ((t as u8) as char).to_string()
        } else {
            t.to_string()
        };
        let b = &self.base;
        format!(
            "{ts} {} {} {} {} {} {}",
            b.x,
            b.y,
            b.x2,
            b.y2,
            b.flags | DIODE_FLAG_MODEL,
            crate::models::escape(&self.model_name)
        )
    }
}

impl Elm for DiodeElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Diode
    }
    fn dump_type(&self) -> i32 {
        'd' as i32
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn dump(&self) -> String {
        self.dump_with_type(self.dump_type())
    }

    fn dump_model(&self) -> Option<String> {
        if self.model.built_in || self.model.dumped {
            return None;
        }
        Some(self.model.dump())
    }

    fn update_models(&mut self) {}

    fn internal_node_count(&self) -> usize {
        if self.has_resistance {
            1
        } else {
            0
        }
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(16);
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        if self.has_resistance {
            let n2 = self.base.nodes[2];
            self.diode.stamp(n0, n2, st);
            st.stamp_resistor(n1, n2, self.model.series_resistance);
        } else {
            self.diode.stamp(n0, n1, st);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let v = self.base.volts[0] - self.base.volts[self.diode_end_node];
        self.diode.do_step(v, st);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let v = self.base.volts[0] - self.base.volts[self.diode_end_node];
        self.base.current = self.diode.calculate_current(v);
    }

    fn reset(&mut self) {
        self.diode.reset();
        for i in 0..self.base.volts.len() {
            self.base.volts[i] = 0.0;
        }
        self.base.curcount = 0.0;
    }

    fn step_finished(&mut self, st: &mut State) {
        // Stop for huge currents that make the simulator act weird.
        if self.base.current.abs() > 1e12 {
            st.stop_message = Some("max current exceeded".to_string());
        }
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        if self.model.old_style {
            arr[0] = "diode".to_string();
        } else {
            arr[0] = format!("diode ({})", self.model_name);
        }
        arr[1] = format!("I = {}", units::get_current_text(self.get_current()));
        arr[2] = format!("Vd = {}", units::get_voltage_text(self.get_voltage_diff()));
        arr[3] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
        if self.model.old_style {
            arr[4] = format!("Vf = {}", units::get_voltage_text(self.model.fwdrop));
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.draw_diode(d, ctx);
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n == 0 {
            let names: Vec<String> = Vec::new();
            return Some(crate::elm::EditInfo::choice("Model", names, 0));
        }
        None
    }

    fn shortcut(&self) -> char {
        'd'
    }
}

impl DiodeElm {
    pub fn draw_diode(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        const HS: f64 = 8.0;
        let (point1, point2, lead1, lead2) = (
            self.base.point1,
            self.base.point2,
            self.base.lead1,
            self.base.lead2,
        );
        self.set_bbox_pts(point1, point2, HS);
        let (v1, v2) = (self.base.volts[0], self.base.volts[1]);
        self.draw2leads(d, ctx);

        // The arrow body.
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(v1, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (pa0, pa1) = interp_point2(lead1, lead2, 0.0, HS);
        let (c0, c1) = interp_point2(lead1, lead2, 1.0, HS);
        d.fill_polygon(&[pa0.x, pa1.x, lead2.x], &[pa0.y, pa1.y, lead2.y]);
        // The cathode bar.
        let c = ctx.voltage_color(v2, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        draw_thick_line(d, c0, c1);
    }
}

/// `ZenerElm`.
pub struct ZenerElm {
    pub d: DiodeElm,
}

impl ZenerElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore) -> Self {
        ZenerElm {
            d: DiodeElm::new(x, y, models, "default-zener"),
        }
    }

    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
    ) -> Option<Self> {
        Some(ZenerElm {
            d: DiodeElm::undump(x1, y1, x2, y2, f, toks, models, "default-zener", true)?,
        })
    }
}

impl Elm for ZenerElm {
    fn base(&self) -> &crate::elm::Base {
        &self.d.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.d.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Zener
    }
    fn dump_type(&self) -> i32 {
        'z' as i32
    }
    fn dump(&self) -> String {
        self.d.dump_with_type('z' as i32)
    }
    fn dump_model(&self) -> Option<String> {
        self.d.dump_model()
    }
    fn non_linear(&self) -> bool {
        true
    }
    fn internal_node_count(&self) -> usize {
        self.d.internal_node_count()
    }
    fn set_points(&mut self) {
        self.d.set_points();
    }
    fn stamp(&mut self, st: &mut State) {
        self.d.stamp(st);
    }
    fn do_step(&mut self, st: &mut State) {
        self.d.do_step(st);
    }
    fn calculate_current(&mut self, st: &mut State) {
        self.d.calculate_current(st);
    }
    fn reset(&mut self) {
        self.d.reset();
    }
    fn step_finished(&mut self, st: &mut State) {
        self.d.step_finished(st);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        self.d.get_info(arr);
        arr[0] = "Zener diode".to_string();
        arr[5] = format!(
            "Vz = {}",
            units::get_voltage_text(self.d.model.breakdown_voltage)
        );
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.d.draw_diode(d, ctx);
        let lead1 = self.d.base.lead1;
        let lead2 = self.d.base.lead2;
        let (c0, c1) = interp_point2(lead1, lead2, 1.0, 8.0);
        let w0 = crate::geom::interp_point_offset(c0, c1, -0.2, -8.0);
        let w1 = crate::geom::interp_point_offset(c1, c0, -0.2, -8.0);
        draw_thick_line(d, w0, c0);
        draw_thick_line(d, w1, c1);
        self.d.do_dots(d, ctx);
        self.d.draw_posts(d, ctx);
    }
    fn shortcut(&self) -> char {
        'z'
    }
}

/// `LEDElm`.
pub struct LedElm {
    pub d: DiodeElm,
    pub color_r: f64,
    pub color_g: f64,
    pub color_b: f64,
    pub max_brightness_current: f64,
}

impl LedElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore) -> Self {
        LedElm {
            d: DiodeElm::new(x, y, models, "default-led"),
            color_r: 1.0,
            color_g: 0.0,
            color_b: 0.0,
            max_brightness_current: 0.01,
        }
    }

    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
    ) -> Option<Self> {
        let mut d = DiodeElm::undump(x1, y1, x2, y2, f, toks, models, "default-led", false)?;
        // The old LED format used a hard-coded forward drop when no model was
        // recorded.
        if f & (DIODE_FLAG_MODEL | DIODE_FLAG_FWDROP) == 0 {
            d.model = models.diode_with_parameters(2.1024259, 0.0);
            d.model_name = d.model.name.clone();
            d.setup(models);
        }
        let color_r = toks.next_f64()?;
        let color_g = toks.next_f64()?;
        let color_b = toks.next_f64()?;
        let max_brightness_current = toks.next_f64().unwrap_or(0.01);
        Some(LedElm {
            d,
            color_r,
            color_g,
            color_b,
            max_brightness_current,
        })
    }
}

impl Elm for LedElm {
    fn base(&self) -> &crate::elm::Base {
        &self.d.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.d.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Led
    }
    fn dump_type(&self) -> i32 {
        162
    }
    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.d.dump_with_type(162),
            self.color_r,
            self.color_g,
            self.color_b,
            self.max_brightness_current
        )
    }
    fn dump_model(&self) -> Option<String> {
        self.d.dump_model()
    }
    fn non_linear(&self) -> bool {
        true
    }
    fn internal_node_count(&self) -> usize {
        self.d.internal_node_count()
    }
    fn set_points(&mut self) {
        self.d.set_points();
    }
    fn stamp(&mut self, st: &mut State) {
        self.d.stamp(st);
    }
    fn do_step(&mut self, st: &mut State) {
        self.d.do_step(st);
    }
    fn calculate_current(&mut self, st: &mut State) {
        self.d.calculate_current(st);
    }
    fn reset(&mut self) {
        self.d.reset();
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        self.d.get_info(arr);
        if self.d.model.old_style {
            arr[0] = "LED".to_string();
        } else {
            arr[0] = format!("LED ({})", self.d.model_name);
        }
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        if self.d.needs_highlight(ctx) || ctx.is_dragging() {
            self.d.draw_diode(d, ctx);
            self.d.do_dots(d, ctx);
            self.d.draw_posts(d, ctx);
            return;
        }
        const CR: i32 = 12;
        let (point1, point2) = (self.d.base.point1, self.d.base.point2);
        let dn = self.d.base.dn;
        let lead1 = interp_point(point1, point2, 0.5 - CR as f64 / dn);
        let lead2 = interp_point(point1, point2, 0.5 + CR as f64 / dn);
        let center = interp_point(point1, point2, 0.5);
        let hl = false;
        let c = ctx.voltage_color(self.d.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        let c = ctx.voltage_color(self.d.base.volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, lead2, point2);

        d.set_color(&crate::color::Color::GRAY);
        draw_thick_circle(d, center.x as f64, center.y as f64, CR as f64);
        let cr2 = CR - 4;
        let mut w = self.d.base.current / self.max_brightness_current;
        if w > 0.0 {
            w = 255.0 * (1.0 + 0.2 * w.ln());
        }
        w = w.clamp(0.0, 255.0);
        let cc = crate::color::Color::rgb(
            (self.color_r * w) as i32,
            (self.color_g * w) as i32,
            (self.color_b * w) as i32,
        );
        d.set_color(&cc);
        d.fill_oval(center.x - cr2, center.y - cr2, cr2 * 2, cr2 * 2);
        self.d.set_bbox_pts(point1, point2, cr2 as f64);
        let cur = self.d.base.current;
        let b = &mut self.d.base;
        b.curcount = crate::elm::dot_count_add(-cur, b.curcount, ctx.s);
        let ccount = self.d.base.curcount;
        self.d.draw_dots_range(d, ctx, point1, lead1, ccount);
        self.d.draw_dots_range(d, ctx, point2, lead2, -ccount);
        self.d.draw_posts(d, ctx);
    }
    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(
                crate::elm::EditInfo::text("Red Value (0-1)", self.color_r)
                    .with_dimensionless(true),
            ),
            1 => Some(
                crate::elm::EditInfo::text("Green Value (0-1)", self.color_g)
                    .with_dimensionless(true),
            ),
            2 => Some(
                crate::elm::EditInfo::text("Blue Value (0-1)", self.color_b)
                    .with_dimensionless(true),
            ),
            3 => Some(crate::elm::EditInfo::text(
                "Max Brightness Current (A)",
                self.max_brightness_current,
            )),
            _ => self.d.edit_info(n.wrapping_sub(4)),
        }
    }
    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        match n {
            0 => self.color_r = ei.value,
            1 => self.color_g = ei.value,
            2 => self.color_b = ei.value,
            3 => self.max_brightness_current = ei.value,
            _ => self.d.set_edit_value(n.wrapping_sub(4), ei, st),
        }
    }
    fn shortcut(&self) -> char {
        'l'
    }
}

/// `TransistorElm` — node 0 is the base, 1 the collector, 2 the emitter.
pub struct TransistorElm {
    pub base: crate::elm::Base,
    pub pnp: i32,
    pub beta: f64,
    pub gmin: f64,
    pub model_name: String,
    pub model: TransistorModel,
    pub vcrit: f64,
    pub lastvbc: f64,
    pub lastvbe: f64,
    pub ic: f64,
    pub ie: f64,
    pub ib: f64,
    pub curcount_c: f64,
    pub curcount_e: f64,
    pub curcount_b: f64,
    pub is_pnp: bool,
}

const TRANSISTOR_FLAG_FLIP: i32 = 1;

impl TransistorElm {
    pub fn new(x: i32, y: i32, pnpflag: bool, models: &mut ModelStore) -> Self {
        let model = models.transistor_with_name_or_copy("default", None);
        let mut e = TransistorElm {
            base: crate::elm::Base::at(x, y),
            pnp: if pnpflag { -1 } else { 1 },
            beta: 100.0,
            gmin: 0.0,
            model_name: model.name.clone(),
            model,
            vcrit: 0.0,
            lastvbc: 0.0,
            lastvbe: 0.0,
            ic: 0.0,
            ie: 0.0,
            ib: 0.0,
            curcount_c: 0.0,
            curcount_e: 0.0,
            curcount_b: 0.0,
            is_pnp: pnpflag,
        };
        e.setup(models);
        e
    }

    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
    ) -> Option<Self> {
        let pnp = toks.next_i32()?;
        let mut beta = 100.0;
        let mut model_name = "default".to_string();
        let mut volts = [0.0f64; 3];
        if let (Some(vbe), Some(vbc)) = (toks.next_f64(), toks.next_f64()) {
            volts[0] = 0.0;
            volts[1] = -vbe;
            volts[2] = -vbc;
            if let Some(b) = toks.next_f64() {
                beta = b;
            }
            if let Some(m) = toks.next() {
                model_name = crate::models::unescape(&m);
            }
        }
        let model = models.transistor_with_name_or_copy(&model_name, None);
        let mut e = TransistorElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            pnp,
            beta,
            gmin: 0.0,
            model_name: model.name.clone(),
            model,
            vcrit: 0.0,
            lastvbc: -volts[2],
            lastvbe: -volts[1],
            ic: 0.0,
            ie: 0.0,
            ib: 0.0,
            curcount_c: 0.0,
            curcount_e: 0.0,
            curcount_b: 0.0,
            is_pnp: pnp == -1,
        };
        e.base.alloc(3);
        e.base.volts.copy_from_slice(&volts);
        e.setup(models);
        Some(e)
    }

    pub fn setup(&mut self, models: &mut ModelStore) {
        let old = self.model.clone();
        self.model = models.transistor_with_name_or_copy(&self.model_name, Some(&old));
        self.model_name = self.model.name.clone();
        self.vcrit = VT * (VT / (2.0f64.sqrt() * self.model.sat_cur)).ln();
        self.base.no_diagonal = true;
    }

    /// `TransistorElm.limitStep`.
    fn limit_step(&mut self, vnew: f64, vold: f64, st: &mut State) -> f64 {
        let mut vnew = vnew;
        if vnew > self.vcrit && (vnew - vold).abs() > VT + VT {
            if vold > 0.0 {
                let arg = 1.0 + (vnew - vold) / VT;
                if arg > 0.0 {
                    vnew = vold + VT * arg.ln();
                } else {
                    vnew = self.vcrit;
                }
            } else {
                vnew = VT * (vnew / VT).ln();
            }
            st.converged = false;
        }
        vnew
    }
}

impl Elm for TransistorElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Transistor
    }
    fn dump_type(&self) -> i32 {
        't' as i32
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {} {}",
            self.dump_base(),
            self.pnp,
            self.base.volts[0] - self.base.volts[1],
            self.base.volts[0] - self.base.volts[2],
            self.beta,
            crate::models::escape(&self.model_name)
        )
    }

    fn dump_model(&self) -> Option<String> {
        if self.model.built_in || self.model.dumped {
            return None;
        }
        Some(self.model.dump())
    }

    fn post_count(&self) -> usize {
        3
    }

    fn set_points(&mut self) {
        self.base_set_points();
        if self.base.flags & TRANSISTOR_FLAG_FLIP != 0 {
            self.base.dsign = -self.base.dsign;
        }
    }

    fn stamp(&mut self, st: &mut State) {
        for i in 0..3 {
            let n = self.base.nodes[i];
            st.stamp_non_linear(n);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let pnp = self.pnp as f64;
        let mut vbc = pnp * (self.base.volts[0] - self.base.volts[1]);
        let mut vbe = pnp * (self.base.volts[0] - self.base.volts[2]);
        if (vbc - self.lastvbc).abs() > 0.01 || (vbe - self.lastvbe).abs() > 0.01 {
            st.converged = false;
        }

        // A tiny conductance in parallel with each P-N junction avoids a
        // singular matrix.
        self.gmin = 1e-12;
        if st.sub_iterations > 100 {
            self.gmin = (-9.0 * 10f64.ln() * (1.0 - st.sub_iterations as f64 / 300.0)).exp();
            if self.gmin > 0.1 {
                self.gmin = 0.1;
            }
        }

        vbc = self.limit_step(vbc, self.lastvbc, st);
        vbe = self.limit_step(vbe, self.lastvbe, st);
        self.lastvbc = vbc;
        self.lastvbe = vbe;

        // DC model parameters, from Spice 3f5 bjtload.c.
        let csat = self.model.sat_cur;
        let oik = self.model.inv_roll_off_f;
        let c2 = self.model.be_leak_cur;
        let vte = self.model.leak_be_emission_coeff * VT;
        let oikr = self.model.inv_roll_off_r;
        let c4 = self.model.bc_leak_cur;
        let vtc = self.model.leak_bc_emission_coeff * VT;

        let mut vtn = VT * self.model.emission_coeff_f;
        let (cbe, gbe, cben, gben);
        if vbe > -5.0 * vtn {
            let evbe = (vbe / vtn).exp();
            cbe = csat * (evbe - 1.0) + self.gmin * vbe;
            gbe = csat * evbe / vtn + self.gmin;
            if c2 == 0.0 {
                cben = 0.0;
                gben = 0.0;
            } else {
                let evben = (vbe / vte).exp();
                cben = c2 * (evben - 1.0);
                gben = c2 * evben / vte;
            }
        } else {
            gbe = -csat / vbe + self.gmin;
            cbe = gbe * vbe;
            gben = -c2 / vbe;
            cben = gben * vbe;
        }
        vtn = VT * self.model.emission_coeff_r;
        let (cbc, gbc, cbcn, gbcn);
        if vbc > -5.0 * vtn {
            let evbc = (vbc / vtn).exp();
            cbc = csat * (evbc - 1.0) + self.gmin * vbc;
            gbc = csat * evbc / vtn + self.gmin;
            if c4 == 0.0 {
                cbcn = 0.0;
                gbcn = 0.0;
            } else {
                let evbcn = (vbc / vtc).exp();
                cbcn = c4 * (evbcn - 1.0);
                gbcn = c4 * evbcn / vtc;
            }
        } else {
            gbc = -csat / vbc + self.gmin;
            cbc = gbc * vbc;
            gbcn = -c4 / vbc;
            cbcn = gbcn * vbc;
        }

        // Base charge terms.
        let q1 =
            1.0 / (1.0 - self.model.inv_early_volt_f * vbc - self.model.inv_early_volt_r * vbe);
        let (qb, dqbdve, dqbdvc);
        if oik == 0.0 && oikr == 0.0 {
            qb = q1;
            dqbdve = q1 * qb * self.model.inv_early_volt_r;
            dqbdvc = q1 * qb * self.model.inv_early_volt_f;
        } else {
            let q2 = oik * cbe + oikr * cbc;
            let arg = (1.0 + 4.0 * q2).max(0.0);
            let sqarg = if arg != 0.0 { arg.sqrt() } else { 1.0 };
            qb = q1 * (1.0 + sqarg) / 2.0;
            dqbdve = q1 * (qb * self.model.inv_early_volt_r + oik * gbe / sqarg);
            dqbdvc = q1 * (qb * self.model.inv_early_volt_f + oikr * gbc / sqarg);
        }

        let cex = cbe;
        let gex = gbe;
        let cc = (cex - cbc) / qb - cbc / self.model.beta_r - cbcn;
        let cb = cbe / self.beta + cben + cbc / self.model.beta_r + cbcn;

        let pnpf = self.pnp as f64;
        self.ic = pnpf * cc;
        self.ib = pnpf * cb;
        self.ie = pnpf * (-cc - cb);

        let gpi = gbe / self.beta + gben;
        let gmu = gbc / self.model.beta_r + gbcn;
        let go = (gbc + (cex - cbc) * dqbdvc / qb) / qb;
        let gm = (gex - (cex - cbc) * dqbdve / qb) / qb - go;

        let ceqbe = pnpf * (cc + cb - vbe * (gm + go + gpi) + vbc * go);
        let ceqbc = pnpf * (-cc + vbe * (gm + go) - vbc * (gmu + go));

        let (n0, n1, n2) = (self.base.nodes[0], self.base.nodes[1], self.base.nodes[2]);
        st.stamp_matrix(n1, n1, gmu + go);
        st.stamp_matrix(n1, n0, -gmu + gm);
        st.stamp_matrix(n1, n2, -gm - go);
        st.stamp_matrix(n0, n0, gpi + gmu);
        st.stamp_matrix(n0, n2, -gpi);
        st.stamp_matrix(n0, n1, -gmu);
        st.stamp_matrix(n2, n0, -gpi - gm);
        st.stamp_matrix(n2, n1, -go);
        st.stamp_matrix(n2, n2, gpi + gm + go);

        st.stamp_right_side(n0, -ceqbe - ceqbc);
        st.stamp_right_side(n1, ceqbc);
        st.stamp_right_side(n2, ceqbe);
    }

    fn reset(&mut self) {
        if self.base.volts.len() >= 3 {
            self.base.volts[0] = 0.0;
            self.base.volts[1] = 0.0;
            self.base.volts[2] = 0.0;
        }
        self.lastvbc = 0.0;
        self.lastvbe = 0.0;
        self.curcount_c = 0.0;
        self.curcount_e = 0.0;
        self.curcount_b = 0.0;
    }

    fn step_finished(&mut self, st: &mut State) {
        if self.ic.abs() > 1e12 || self.ib.abs() > 1e12 {
            st.stop_message = Some("max current exceeded".to_string());
        }
    }

    fn get_power(&self) -> f64 {
        (self.base.volts[0] - self.base.volts[2]) * self.ib
            + (self.base.volts[1] - self.base.volts[2]) * self.ic
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        match n {
            0 => -self.ib,
            1 => -self.ic,
            _ => -self.ie,
        }
    }

    fn can_view_in_scope(&self) -> bool {
        true
    }

    fn get_scope_value(&self, x: i32) -> f64 {
        use crate::scope::*;
        match x {
            VAL_IB => self.ib,
            VAL_IC => self.ic,
            VAL_IE => self.ie,
            VAL_VBE => self.base.volts[0] - self.base.volts[2],
            VAL_VBC => self.base.volts[0] - self.base.volts[1],
            VAL_VCE => self.base.volts[1] - self.base.volts[2],
            VAL_POWER => self.get_power(),
            _ => 0.0,
        }
    }

    fn get_scope_units(&self, x: i32) -> i32 {
        use crate::scope::*;
        match x {
            VAL_IB | VAL_IC | VAL_IE => UNITS_A,
            VAL_POWER => UNITS_W,
            _ => UNITS_V,
        }
    }

    fn get_scope_text(&self, x: i32) -> String {
        use crate::scope::*;
        let t = match x {
            VAL_IB => "Ib",
            VAL_IC => "Ic",
            VAL_IE => "Ie",
            VAL_VBE => "Vbe",
            VAL_VBC => "Vbc",
            VAL_VCE => "Vce",
            VAL_POWER => "P",
            _ => "",
        };
        format!("transistor, {t}")
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = format!(
            "transistor ({}) β={}",
            if self.pnp == -1 { "PNP" } else { "NPN" },
            units::show_format(self.beta)
        );
        let vbc = self.base.volts[0] - self.base.volts[1];
        let vbe = self.base.volts[0] - self.base.volts[2];
        let vce = self.base.volts[1] - self.base.volts[2];
        let pnp = self.pnp as f64;
        arr[1] = if vbc * pnp > 0.2 {
            if vbe * pnp > 0.2 {
                "saturation"
            } else {
                "reverse active"
            }
        } else if vbe * pnp > 0.2 {
            "fwd active"
        } else {
            "cutoff"
        }
        .to_string();
        arr[2] = format!("Ic = {}", units::get_current_text(self.ic));
        arr[3] = format!("Ib = {}", units::get_current_text(self.ib));
        arr[4] = format!("Vbe = {}", units::get_voltage_text(vbe));
        arr[5] = format!("Vbc = {}", units::get_voltage_text(vbc));
        arr[6] = format!("Vce = {}", units::get_voltage_text(vce));
        arr[7] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
    }

    fn post(&self, n: usize) -> Point {
        // Collector and emitter posts are offset perpendicular to the base.
        let (point1, point2) = (self.base.point1, self.base.point2);
        let hs = 16.0;
        let mut dsign = self.base.dsign as f64;
        if self.base.flags & TRANSISTOR_FLAG_FLIP != 0 {
            dsign = -dsign;
        }
        let hs2 = hs * dsign * self.pnp as f64;
        match n {
            0 => point1,
            1 => crate::geom::interp_point_offset(point1, point2, 1.0, hs2),
            _ => crate::geom::interp_point_offset(point1, point2, 1.0, -hs2),
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.set_bbox_pts(self.base.point1, self.base.point2, 16.0);
        let hl = self.needs_highlight(ctx);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (point1, point2) = (self.base.point1, self.base.point2);
        let dn = self.base.dn;
        let mut dsign = self.base.dsign as f64;
        if self.base.flags & TRANSISTOR_FLAG_FLIP != 0 {
            dsign = -dsign;
        }
        let hs = 16.0;
        let hs2 = hs * dsign * self.pnp as f64;
        let (coll0, emit0) = interp_point2(point1, point2, 1.0, hs2);
        let (coll1, emit1) = interp_point2(
            point1,
            point2,
            1.0 - 13.0 / dn,
            6.0 * dsign * self.pnp as f64,
        );
        let base_pt = interp_point(point1, point2, 1.0 - 16.0 / dn);
        let (rect0, rect1) = interp_point2(point1, point2, 1.0 - 16.0 / dn, hs);
        let (rect2, rect3) = interp_point2(point1, point2, 1.0 - 13.0 / dn, hs);

        let c = ctx.voltage_color(self.base.volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, coll0, coll1);
        let c = ctx.voltage_color(self.base.volts[2], hl);
        d.set_color(&c);
        draw_thick_line(d, emit0, emit1);

        let gray = ctx.s.light_gray_color.clone();
        d.set_color(&gray);
        let arrow = if self.pnp == 1 {
            arrow_polygon(emit1, emit0, 8.0, 4.0)
        } else {
            let pt = crate::geom::interp_point_offset(
                point1,
                point2,
                1.0 - 11.0 / dn,
                -5.0 * dsign * self.pnp as f64,
            );
            arrow_polygon(emit0, pt, 8.0, 4.0)
        };
        d.fill_polygon(&arrow.xpoints, &arrow.ypoints);

        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        if ctx.s.power_check {
            d.set_color(&crate::color::Color::GRAY);
        }
        draw_thick_line(d, point1, base_pt);

        let (ib, ic, ie) = (self.ib, self.ic, self.ie);
        self.curcount_b = crate::elm::dot_count_add(-ib, self.curcount_b, ctx.s);
        self.curcount_c = crate::elm::dot_count_add(-ic, self.curcount_c, ctx.s);
        self.curcount_e = crate::elm::dot_count_add(-ie, self.curcount_e, ctx.s);
        self.draw_dots_range(d, ctx, base_pt, point1, self.curcount_b);
        self.draw_dots_range(d, ctx, coll1, coll0, self.curcount_c);
        self.draw_dots_range(d, ctx, emit1, emit0, self.curcount_e);

        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        d.fill_polygon(
            &[rect0.x, rect2.x, rect3.x, rect1.x],
            &[rect0.y, rect2.y, rect3.y, rect1.y],
        );

        if (hl || ctx.is_dragging()) && self.base.dy == 0 {
            let ds = crate::geom::isign(self.base.dx);
            let white = ctx.s.white_color.clone();
            d.set_color(&white);
            let (size, bold) = ctx.s.units_font;
            d.set_font(size, bold);
            d.draw_string("B", base_pt.x - 10 * ds, base_pt.y - 5);
            d.draw_string("C", coll0.x - 3 + 9 * ds, coll0.y + 4);
            d.draw_string("E", emit0.x - 3 + 9 * ds, emit0.y + 4);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("Beta/hFE", self.beta).with_dimensionless(true)),
            1 => Some(crate::elm::EditInfo::checkbox(
                "Swap E/C",
                self.beta,
                self.base.flags & TRANSISTOR_FLAG_FLIP != 0,
            )),
            2 => Some(crate::elm::EditInfo::choice("Model", Vec::new(), 0)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            self.beta = ei.value;
        }
        if n == 1 {
            if ei.checked() {
                self.base.flags |= TRANSISTOR_FLAG_FLIP;
            } else {
                self.base.flags &= !TRANSISTOR_FLAG_FLIP;
            }
            self.set_points();
        }
    }
}

/// `CircuitElm.calcArrow`.
fn arrow_polygon(a: Point, b: Point, al: f64, aw: f64) -> crate::geom::Polygon {
    let mut poly = crate::geom::Polygon::new();
    let len = crate::geom::distance(a, b);
    poly.add_point(b.x, b.y);
    if len == 0.0 {
        return poly;
    }
    let (p1, p2) = interp_point2(a, b, 1.0 - al / len, aw);
    poly.add_point(p1.x, p1.y);
    poly.add_point(p2.x, p2.y);
    poly
}

/// N-MOSFET / P-MOSFET and the shared `MosfetElm` body.
pub struct MosfetElm {
    pub base: crate::elm::Base,
    pub pnp: i32,
    pub vt: f64,
    pub beta: f64,
    pub diode_b1: Diode,
    pub diode_b2: Diode,
    pub diode_current1: f64,
    pub diode_current2: f64,
    pub body_current: f64,
    pub curcount_body1: f64,
    pub curcount_body2: f64,
    pub body_terminal: usize,
    pub lastv0: f64,
    pub lastv1: f64,
    pub lastv2: f64,
    pub ids: f64,
    pub mode: i32,
    pub gm: f64,
    pub global_flags: i32,
}

/// `MosfetElm.FLAG_PNP`.
pub const MOS_FLAG_PNP: i32 = 1;
pub const MOS_FLAG_SHOWVT: i32 = 2;
pub const MOS_FLAG_DIGITAL: i32 = 4;
pub const MOS_FLAG_FLIP: i32 = 8;
pub const MOS_FLAG_HIDE_BULK: i32 = 16;
pub const MOS_FLAG_BODY_DIODE: i32 = 32;
pub const MOS_FLAG_BODY_TERMINAL: i32 = 64;
pub const MOS_FLAGS_GLOBAL: i32 = MOS_FLAG_HIDE_BULK | MOS_FLAG_DIGITAL;

/// The original's `static int globalFlags`.
pub static MOS_GLOBAL_FLAGS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

impl MosfetElm {
    pub fn new(x: i32, y: i32, pnpflag: bool, default_model: &DiodeModel) -> Self {
        let mut flags = if pnpflag { MOS_FLAG_PNP } else { 0 };
        flags |= MOS_FLAG_BODY_DIODE;
        let mut e = MosfetElm {
            base: crate::elm::Base::at(x, y),
            pnp: if pnpflag { -1 } else { 1 },
            vt: 1.5,
            beta: 0.02,
            diode_b1: Diode::new(),
            diode_b2: Diode::new(),
            diode_current1: 0.0,
            diode_current2: 0.0,
            body_current: 0.0,
            curcount_body1: 0.0,
            curcount_body2: 0.0,
            body_terminal: 1,
            lastv0: 0.0,
            lastv1: 0.0,
            lastv2: 0.0,
            ids: 0.0,
            mode: 0,
            gm: 0.0,
            global_flags: 0,
        };
        e.base.flags = flags;
        e.base.no_diagonal = true;
        e.diode_b1.setup(default_model);
        e.diode_b2.setup(default_model);
        e.base.alloc(3);
        e
    }

    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        default_model: &DiodeModel,
    ) -> Self {
        let vt = toks.next_f64().unwrap_or(1.5);
        let beta = toks.next_f64().unwrap_or(0.02);
        let mut e = MosfetElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            pnp: if f & MOS_FLAG_PNP != 0 { -1 } else { 1 },
            vt,
            beta,
            diode_b1: Diode::new(),
            diode_b2: Diode::new(),
            diode_current1: 0.0,
            diode_current2: 0.0,
            body_current: 0.0,
            curcount_body1: 0.0,
            curcount_body2: 0.0,
            body_terminal: 1,
            lastv0: 0.0,
            lastv1: 0.0,
            lastv2: 0.0,
            ids: 0.0,
            mode: 0,
            gm: 0.0,
            global_flags: f & MOS_FLAGS_GLOBAL,
        };
        e.base.no_diagonal = true;
        e.diode_b1.setup(default_model);
        e.diode_b2.setup(default_model);
        e.base.alloc(e.post_count());
        e
    }

    fn draw_digital(&self) -> bool {
        self.base.flags & MOS_FLAG_DIGITAL != 0
    }

    fn show_bulk(&self) -> bool {
        self.base.flags & (MOS_FLAG_DIGITAL | MOS_FLAG_HIDE_BULK) == 0
    }

    fn has_body_terminal(&self) -> bool {
        self.base.flags & MOS_FLAG_BODY_TERMINAL != 0 && self.do_body_diode()
    }

    fn do_body_diode(&self) -> bool {
        self.base.flags & MOS_FLAG_BODY_DIODE != 0 && self.show_bulk()
    }

    fn non_convergence(&self, last: f64, now: f64, st: &State) -> bool {
        let mut diff = (last - now).abs();
        // High-beta MOSFETs are more sensitive to small differences, so the
        // convergence test is stricter for them.
        if self.beta > 1.0 {
            diff *= 100.0;
        }
        if diff < 0.01 {
            return false;
        }
        if st.sub_iterations > 10 && diff < now.abs() * 0.001 {
            return false;
        }
        if st.sub_iterations > 100 && diff < 0.01 + (st.sub_iterations - 100) as f64 * 0.0001 {
            return false;
        }
        true
    }

    /// `MosfetElm.calculate(finished)`.
    fn calculate(&mut self, finished: bool, st: &mut State) {
        let vs: [f64; 3] = if finished {
            [self.base.volts[0], self.base.volts[1], self.base.volts[2]]
        } else {
            // Limit voltage changes to 0.5 V.
            let mut v = [self.base.volts[0], self.base.volts[1], self.base.volts[2]];
            if v[1] > self.lastv1 + 0.5 {
                v[1] = self.lastv1 + 0.5;
            }
            if v[1] < self.lastv1 - 0.5 {
                v[1] = self.lastv1 - 0.5;
            }
            if v[2] > self.lastv2 + 0.5 {
                v[2] = self.lastv2 + 0.5;
            }
            if v[2] < self.lastv2 - 0.5 {
                v[2] = self.lastv2 - 0.5;
            }
            v
        };

        let mut source = 1usize;
        let mut drain = 2usize;
        let pnp = self.pnp as f64;
        // If source voltage > drain (for NPN), swap source and drain
        // (opposite for PNP).
        if pnp * vs[1] > pnp * vs[2] {
            source = 2;
            drain = 1;
        }
        let gate = 0usize;
        let mut vgs = vs[gate] - vs[source];
        let mut vds = vs[drain] - vs[source];
        if !finished
            && (self.non_convergence(self.lastv1, vs[1], st)
                || self.non_convergence(self.lastv2, vs[2], st)
                || self.non_convergence(self.lastv0, vs[0], st))
        {
            st.converged = false;
        }
        self.lastv0 = vs[0];
        self.lastv1 = vs[1];
        self.lastv2 = vs[2];
        let realvgs = vgs;
        let realvds = vds;
        vgs *= pnp;
        vds *= pnp;
        let gds;
        if vgs < self.vt {
            // Should be all zero, but that causes a singular matrix, so treat
            // it as a large resistor instead.
            gds = 1e-8;
            self.ids = vds * gds;
            self.gm = 0.0;
            self.mode = 0;
        } else if vds < vgs - self.vt {
            // linear
            self.ids = self.beta * ((vgs - self.vt) * vds - vds * vds * 0.5);
            self.gm = self.beta * vds;
            gds = self.beta * (vgs - vds - self.vt);
            self.mode = 1;
        } else {
            // saturation; Gds = 0
            self.gm = self.beta * (vgs - self.vt);
            gds = 1e-8;
            self.ids =
                0.5 * self.beta * (vgs - self.vt) * (vgs - self.vt) + (vds - (vgs - self.vt)) * gds;
            self.mode = 2;
        }

        if self.do_body_diode() {
            let v1 = self.base.volts[self.body_terminal] - self.base.volts[1];
            let v2 = self.base.volts[self.body_terminal] - self.base.volts[2];
            self.diode_b1.do_step(pnp * v1, st);
            self.diode_current1 = self.diode_b1.calculate_current(pnp * v1) * pnp;
            self.diode_b2.do_step(pnp * v2, st);
            self.diode_current2 = self.diode_b2.calculate_current(pnp * v2) * pnp;
        } else {
            self.diode_current1 = 0.0;
            self.diode_current2 = 0.0;
        }

        let ids0 = self.ids;
        // Flip ids if source and drain were swapped above.
        if (source == 2 && self.pnp == 1) || (source == 1 && self.pnp == -1) {
            self.ids = -self.ids;
        }

        if finished {
            return;
        }

        let rs = -pnp * ids0 + gds * realvds + self.gm * realvgs;
        let (ngate, nsource, ndrain) = (
            self.base.nodes[gate],
            self.base.nodes[source],
            self.base.nodes[drain],
        );
        st.stamp_matrix(ndrain, ndrain, gds);
        st.stamp_matrix(ndrain, nsource, -gds - self.gm);
        st.stamp_matrix(ndrain, ngate, self.gm);
        st.stamp_matrix(nsource, ndrain, -gds);
        st.stamp_matrix(nsource, nsource, gds + self.gm);
        st.stamp_matrix(nsource, ngate, -self.gm);
        st.stamp_right_side(ndrain, rs);
        st.stamp_right_side(nsource, -rs);

        self.body_current = self.diode_current1 + self.diode_current2;
    }
}

impl Elm for MosfetElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Mosfet
    }
    fn dump_type(&self) -> i32 {
        'f' as i32
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn dump(&self) -> String {
        format!("{} {} {}", self.dump_base(), self.vt, self.beta)
    }

    fn post_count(&self) -> usize {
        if self.has_body_terminal() {
            4
        } else {
            3
        }
    }

    fn connection_node_count(&self) -> usize {
        self.post_count()
    }

    fn connection_node(&self, n: usize) -> i32 {
        self.base.nodes[n]
    }

    fn internal_node_count(&self) -> usize {
        0
    }

    fn set_points(&mut self) {
        self.base_set_points();
        // These two flags apply to all MOSFETs.
        self.base.flags &= !MOS_FLAGS_GLOBAL;
        self.base.flags |= self.global_flags;
        self.alloc_nodes();
    }

    fn stamp(&mut self, st: &mut State) {
        let (n1, n2) = (self.base.nodes[1], self.base.nodes[2]);
        st.stamp_non_linear(n1);
        st.stamp_non_linear(n2);
        self.body_terminal = if self.has_body_terminal() {
            3
        } else if self.pnp == -1 {
            2
        } else {
            1
        };
        if self.do_body_diode() {
            let bn = self.base.nodes[self.body_terminal];
            if self.pnp == -1 {
                // PNP: diodes conduct when S or D are higher than the body.
                self.diode_b1.stamp(n1, bn, st);
                self.diode_b2.stamp(n2, bn, st);
            } else {
                // NPN: diodes conduct when the body is higher than S or D.
                self.diode_b1.stamp(bn, n1, st);
                self.diode_b2.stamp(bn, n2, st);
            }
        }
    }

    fn do_step(&mut self, st: &mut State) {
        self.calculate(false, st);
    }

    fn step_finished(&mut self, st: &mut State) {
        self.calculate(true, st);
        // Fix current if the body is connected to source or drain.
        if self.body_terminal == 1 {
            self.diode_current1 = -self.diode_current2;
        }
        if self.body_terminal == 2 {
            self.diode_current2 = -self.diode_current1;
        }
    }

    fn reset(&mut self) {
        self.lastv0 = 0.0;
        self.lastv1 = 0.0;
        self.lastv2 = 0.0;
        let n = self.base.volts.len().min(3);
        self.base.volts[..n].fill(0.0);
        self.base.curcount = 0.0;
        self.diode_b1.reset();
        self.diode_b2.reset();
        if self.do_body_diode() && self.body_terminal < self.base.volts.len() {
            self.base.volts[self.body_terminal] = 0.0;
        }
    }

    fn get_current(&self) -> f64 {
        self.ids
    }

    fn get_power(&self) -> f64 {
        let bn = if self.body_terminal < self.base.volts.len() {
            self.base.volts[self.body_terminal]
        } else {
            0.0
        };
        self.ids * (self.base.volts[2] - self.base.volts[1])
            - self.diode_current1 * (self.base.volts[1] - bn)
            - self.diode_current2 * (self.base.volts[2] - bn)
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[2] - self.base.volts[1]
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        !(n1 == 0 || n2 == 0)
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        match n {
            0 => 0.0,
            3 => -self.diode_current1 - self.diode_current2,
            1 => self.ids + self.diode_current1,
            _ => -self.ids + self.diode_current2,
        }
    }

    fn can_view_in_scope(&self) -> bool {
        true
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        let n = if self.pnp == -1 { "p-" } else { "n-" };
        arr[0] = format!(
            "{n}MOSFET (Vt={}, β={})",
            units::get_voltage_text(self.pnp as f64 * self.vt),
            self.beta
        );
        arr[1] = format!(
            "{} = {}",
            if self.pnp == 1 { "Ids" } else { "Isd" },
            units::get_current_text(self.ids)
        );
        arr[2] = format!(
            "Vgs = {}",
            units::get_voltage_text(
                self.base.volts[0] - self.base.volts[if self.pnp == -1 { 2 } else { 1 }]
            )
        );
        arr[3] = format!(
            "{} = {}",
            if self.pnp == 1 { "Vds" } else { "Vsd" },
            units::get_voltage_text(self.base.volts[2] - self.base.volts[1])
        );
        arr[4] = match self.mode {
            0 => "off",
            1 => "linear",
            _ => "saturation",
        }
        .to_string();
        arr[5] = format!("gm = {}", units::get_unit_text(self.gm, "A/V"));
        arr[6] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
    }

    fn post(&self, n: usize) -> Point {
        let (point1, point2) = (self.base.point1, self.base.point2);
        let mut hs2 = 16.0 * self.base.dsign as f64;
        if self.base.flags & MOS_FLAG_FLIP != 0 {
            hs2 = -hs2;
        }
        let (src0, drn0) = interp_point2(point1, point2, 1.0, -hs2);
        match n {
            0 => point1,
            1 => src0,
            2 => drn0,
            _ => interp_point(src0, drn0, 0.5),
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.set_bbox_pts(self.base.point1, self.base.point2, 16.0);
        let (point1, point2) = (self.base.point1, self.base.point2);
        let dn = self.base.dn;
        let hs2 = 16.0
            * self.base.dsign as f64
            * if self.base.flags & MOS_FLAG_FLIP != 0 {
                -1.0
            } else {
                1.0
            };
        let (src0, drn0) = interp_point2(point1, point2, 1.0, -hs2);
        let (src1, drn1) = interp_point2(point1, point2, 1.0 - 22.0 / dn, -hs2);
        let (src2, drn2) = interp_point2(point1, point2, 1.0 - 22.0 / dn, -hs2 * 4.0 / 3.0);
        let (gate0, gate2) = interp_point2(point1, point2, 1.0 - 28.0 / dn, hs2 / 2.0);
        let gate1 = interp_point(gate0, gate2, 0.5);
        let hl = self.needs_highlight(ctx);

        let c = ctx.voltage_color(self.base.volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, src0, src1);
        let c = ctx.voltage_color(self.base.volts[2], hl);
        d.set_color(&c);
        draw_thick_line(d, drn0, drn1);

        let segments: i32 = 6;
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let power = ctx.s.power_check;
        let enhancement = self.vt > 0.0 && self.show_bulk();
        for i in 0..segments {
            if (i == 1 || i == 4) && enhancement {
                continue;
            }
            let v = self.base.volts[1]
                + (self.base.volts[2] - self.base.volts[1]) * i as f64 / segments as f64;
            if !power {
                let c = ctx.voltage_color(v, hl);
                d.set_color(&c);
            }
            let f = i as f64 / segments as f64;
            let ps1 = interp_point(src1, drn1, f);
            let ps2 = interp_point(src1, drn1, f + 1.0 / segments as f64);
            draw_thick_line(d, ps1, ps2);
        }
        if !power {
            let c = ctx.voltage_color(self.base.volts[1], hl);
            d.set_color(&c);
        }
        draw_thick_line(d, src1, src2);
        if !power {
            let c = ctx.voltage_color(self.base.volts[2], hl);
            d.set_color(&c);
        }
        draw_thick_line(d, drn1, drn2);

        let body0 = interp_point(src0, drn0, 0.5);
        let body1 = interp_point(src1, drn1, 0.5);
        if self.show_bulk() {
            let bn = if self.body_terminal < self.base.volts.len() {
                self.base.volts[self.body_terminal]
            } else {
                0.0
            };
            let c = ctx.voltage_color(bn, hl);
            d.set_color(&c);
            if !self.has_body_terminal() {
                draw_thick_line(d, if self.pnp == -1 { drn0 } else { src0 }, body0);
            }
            draw_thick_line(d, body0, body1);
        }

        if !self.draw_digital() {
            let bn = if self.body_terminal < self.base.volts.len() {
                self.base.volts[self.body_terminal]
            } else {
                0.0
            };
            let c = ctx.voltage_color(bn, hl);
            d.set_color(&c);
            let arrow = if self.pnp == 1 {
                if !self.show_bulk() {
                    arrow_polygon(src1, src0, 10.0, 4.0)
                } else {
                    arrow_polygon(body0, body1, 12.0, 5.0)
                }
            } else if !self.show_bulk() {
                arrow_polygon(drn0, drn1, 12.0, 5.0)
            } else {
                arrow_polygon(body1, body0, 12.0, 5.0)
            };
            d.fill_polygon(&arrow.xpoints, &arrow.ypoints);
        }
        if power {
            d.set_color(&crate::color::Color::GRAY);
        }

        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, gate1);
        draw_thick_line(d, gate0, gate2);

        let ids = self.ids;
        self.base.curcount = crate::elm::dot_count_add(-ids, self.base.curcount, ctx.s);
        let cc = self.base.curcount;
        self.draw_dots_range(d, ctx, src0, src1, cc);
        self.draw_dots_range(d, ctx, src1, drn1, cc);
        self.draw_dots_range(d, ctx, drn1, drn0, cc);
        if self.show_bulk() {
            self.curcount_body1 =
                crate::elm::dot_count_add(self.diode_current1, self.curcount_body1, ctx.s);
            self.curcount_body2 =
                crate::elm::dot_count_add(self.diode_current2, self.curcount_body2, ctx.s);
            self.draw_dots_range(d, ctx, src0, body0, -self.curcount_body1);
            self.draw_dots_range(d, ctx, body0, drn0, self.curcount_body2);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Threshold Voltage",
                self.pnp as f64 * self.vt,
            )),
            1 => Some(crate::elm::EditInfo::text("Beta", self.beta)),
            2 => Some(crate::elm::EditInfo::checkbox(
                "Show Bulk",
                0.0,
                self.show_bulk(),
            )),
            3 => Some(crate::elm::EditInfo::checkbox(
                "Swap D/S",
                0.0,
                self.base.flags & MOS_FLAG_FLIP != 0,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            self.vt = self.pnp as f64 * ei.value;
        }
        if n == 1 && ei.value > 0.0 {
            self.beta = ei.value;
        }
        if n == 2 {
            self.global_flags = if !ei.checked() {
                self.global_flags | MOS_FLAG_HIDE_BULK
            } else {
                self.global_flags & !(MOS_FLAG_HIDE_BULK | MOS_FLAG_DIGITAL)
            };
        }
        if n == 3 {
            if ei.checked() {
                self.base.flags |= MOS_FLAG_FLIP;
            } else {
                self.base.flags &= !MOS_FLAG_FLIP;
            }
        }
        self.alloc_nodes();
        self.set_points();
    }
}

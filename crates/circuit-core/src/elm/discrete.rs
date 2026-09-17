// SPDX-License-Identifier: GPL-2.0-or-later
//! Discrete semiconductors and transducers: JFETs, varactor, tunnel diode,
//! triode, SCR/DIAC/TRIAC, thermistor, photoresistor, lamp, DC output and the
//! audio pair. Port of the corresponding CircuitJS1 classes (Copyright (C)
//! Paul Falstad and Iain Sharp).
//!
//! Owned by the discrete workstream. See [`crate::elm::analog`] for the
//! dispatch contract.
//!
//! This module is also the third family module in the registry's dispatch
//! order, so it forwards to [`crate::elm::sources`] and [`crate::elm::measure`]
//! for the elements those modules own.
//!
//! ## Audio elements
//!
//! `AudioOutputElm` and `AudioInputElm` talk to the Web Audio API through GWT
//! `native` methods in the original. A simulation core has no audio device, so
//! both keep their *simulation* behaviour — the output element records one
//! averaged sample per `sampleStep`, the input element reads its sample buffer
//! to drive a rail — and expose the buffer plus a "needs a device" flag. No
//! audio is ever produced or consumed, and nothing here can panic headless.

use crate::draw::{DisplayList, DrawCtx};
use crate::elm::semiconductor::{
    Diode, DiodeElm, MosfetElm, MOS_FLAG_BODY_DIODE, MOS_FLAG_HIDE_BULK, MOS_FLAGS_GLOBAL,
};
use crate::elm::sources::{RailElm, WF_AC};
use crate::elm::{draw_thick_circle, draw_thick_line, Elm, ElmKind};
use crate::geom::{interp_point, interp_point2, isign, Point, Polygon};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

/// `Scope.VAL_R` — the only value selector outside the standard set.
///
/// It is numerically the same as `VAL_IC` in the original too; the lamp uses it
/// for "plot the filament resistance".
pub const VAL_R: i32 = 2;

// ===========================================================================
// JFET
// ===========================================================================

/// `JfetElm` — a depletion-mode junction FET.
///
/// The Java subclassed `MosfetElm` and changed the defaults plus a handful of
/// overrides; the same shape is kept here by embedding a [`MosfetElm`]. The two
/// things `showBulk()`/`doBodyDiode()` would have suppressed are instead
/// suppressed through the flags they read: the body-diode bit is cleared, and
/// `HIDE_BULK` is made global so the MOSFET's own `setPoints` cannot drop it.
pub struct JfetElm {
    pub m: MosfetElm,
    /// The gate-channel junction, which is what makes this a JFET and not a
    /// MOSFET: a forward-biased gate conducts.
    pub diode: Diode,
    pub gate_current: f64,
    pub curcount_g: f64,
    pub curcount_s: f64,
    pub curcount_d: f64,
}

/// `JfetElm.getDefaultThreshold()` — Hayes+Horowitz p155.
pub const JFET_DEFAULT_THRESHOLD: f64 = -4.0;
/// `JfetElm.getDefaultBeta()`.
pub const JFET_DEFAULT_BETA: f64 = 0.00125;

impl JfetElm {
    pub fn new(x: i32, y: i32, pnpflag: bool, models: &mut ModelStore) -> Self {
        let dm = models.get_default_diode();
        let mut m = MosfetElm::new(x, y, pnpflag, &dm);
        m.vt = JFET_DEFAULT_THRESHOLD;
        m.beta = JFET_DEFAULT_BETA;
        m.global_flags |= MOS_FLAG_HIDE_BULK;
        m.base.flags &= !MOS_FLAG_BODY_DIODE;
        m.base.no_diagonal = true;
        let mut diode = Diode::new();
        diode.setup(&dm);
        JfetElm {
            m,
            diode,
            gate_current: 0.0,
            curcount_g: 0.0,
            curcount_s: 0.0,
            curcount_d: 0.0,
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
    ) -> Self {
        let dm = models.get_default_diode();
        let pnpflag = f & crate::elm::semiconductor::MOS_FLAG_PNP != 0;
        // `MosfetElm.undump` would fill in a MOSFET's default threshold and
        // beta when an old file has none, but `JfetElm` inherits
        // `getDefaultThreshold`/`getBackwardCompatibilityBeta` *from its own
        // class* (-4 V, 0.00125) — a JFET coming from a pre-parameter file must
        // not become an enhancement-mode MOSFET. The two tokens are therefore
        // read here.
        let mut m = MosfetElm::new(x1, y1, pnpflag, &dm);
        m.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        m.vt = JFET_DEFAULT_THRESHOLD;
        m.beta = JFET_DEFAULT_BETA;
        if let Some(vt) = toks.next_f64() {
            m.vt = vt;
            if let Some(beta) = toks.next_f64() {
                m.beta = beta;
            }
        }
        m.global_flags = f & MOS_FLAGS_GLOBAL | MOS_FLAG_HIDE_BULK;
        m.base.flags &= !MOS_FLAG_BODY_DIODE;
        m.base.no_diagonal = true;
        m.base.alloc(3);
        let mut diode = Diode::new();
        diode.setup(&dm);
        JfetElm {
            m,
            diode,
            gate_current: 0.0,
            curcount_g: 0.0,
            curcount_s: 0.0,
            curcount_d: 0.0,
        }
    }

    fn pnp(&self) -> f64 {
        self.m.pnp as f64
    }
}

impl Elm for JfetElm {
    fn base(&self) -> &crate::elm::Base {
        &self.m.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.m.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Jfet
    }
    fn dump_type(&self) -> i32 {
        'j' as i32
    }

    fn dump(&self) -> String {
        format!("{} {} {}", self.dump_base(), self.m.vt, self.m.beta)
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn post_count(&self) -> usize {
        3
    }

    fn set_points(&mut self) {
        self.m.set_points();
        self.base_mut().no_diagonal = true;
        self.alloc_nodes();
    }

    fn stamp(&mut self, st: &mut State) {
        self.m.stamp(st);
        let (n0, n1) = (self.m.base.nodes[0], self.m.base.nodes[1]);
        if self.m.pnp < 0 {
            self.diode.stamp(n1, n0, st);
        } else {
            self.diode.stamp(n0, n1, st);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        self.m.do_step(st);
        let (v0, v1) = (self.m.base.volts[0], self.m.base.volts[1]);
        let pnp = self.pnp();
        self.diode.do_step(pnp * (v0 - v1), st);
    }

    fn step_finished(&mut self, st: &mut State) {
        self.m.step_finished(st);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let (v0, v1) = (self.m.base.volts[0], self.m.base.volts[1]);
        let pnp = self.pnp();
        self.gate_current = pnp * self.diode.calculate_current(pnp * (v0 - v1));
    }

    fn reset(&mut self) {
        self.m.reset();
        self.diode.reset();
        self.gate_current = 0.0;
        self.curcount_g = 0.0;
        self.curcount_s = 0.0;
        self.curcount_d = 0.0;
    }

    fn get_current(&self) -> f64 {
        self.m.ids
    }

    fn get_voltage_diff(&self) -> f64 {
        self.m.base.volts[2] - self.m.base.volts[1]
    }

    fn get_power(&self) -> f64 {
        self.m.get_power()
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        match n {
            0 => -self.gate_current,
            1 => self.gate_current + self.m.ids,
            _ => -self.m.ids,
        }
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        true
    }

    fn can_view_in_scope(&self) -> bool {
        true
    }

    fn get_scope_text(&self, _v: i32) -> String {
        format!("{}-JFET", if self.m.pnp == -1 { "p" } else { "n" })
    }

    fn get_scope_value(&self, x: i32) -> f64 {
        use crate::scope::*;
        match x {
            VAL_IB => self.gate_current,
            VAL_IC => self.m.ids,
            VAL_IE => -self.m.ids - self.gate_current,
            VAL_VBE => self.m.base.volts[0] - self.m.base.volts[2],
            VAL_VBC => self.m.base.volts[0] - self.m.base.volts[1],
            VAL_VCE => self.m.base.volts[1] - self.m.base.volts[2],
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

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = format!(
            "{}-JFET (Vt={}, β={})",
            if self.m.pnp == -1 { "p" } else { "n" },
            units::get_voltage_text(self.pnp() * self.m.vt),
            self.m.beta
        );
        arr[1] = format!(
            "{} = {}",
            if self.m.pnp == 1 { "Ids" } else { "Isd" },
            units::get_current_text(self.m.ids)
        );
        arr[2] = format!(
            "Vgs = {}",
            units::get_voltage_text(
                self.m.base.volts[0] - self.m.base.volts[if self.m.pnp == -1 { 2 } else { 1 }]
            )
        );
        arr[3] = format!(
            "Vds = {}",
            units::get_voltage_text(self.m.base.volts[2] - self.m.base.volts[1])
        );
        arr[4] = match self.m.mode {
            0 => "off",
            1 => "linear",
            _ => "saturation",
        }
        .to_string();
        arr[5] = format!("gm = {}", units::get_unit_text(self.m.gm, "A/V"));
        arr[6] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
        arr[7] = format!("Ig = {}", units::get_unit_text(self.gate_current, "A"));
    }

    fn post(&self, n: usize) -> Point {
        self.m.post(n)
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        const HS: f64 = 16.0;
        self.set_bbox_pts(self.m.base.point1, self.m.base.point2, HS);
        let (point1, point2) = (self.m.base.point1, self.m.base.point2);
        let dn = self.m.base.dn;
        let hs2 = HS * self.m.base.dsign as f64;
        let (src0, drn0) = interp_point2(point1, point2, 1.0, -hs2);
        let (src1, drn1) = interp_point2(point1, point2, 1.0, -hs2 / 2.0);
        let (src2, drn2) = interp_point2(point1, point2, 1.0 - 10.0 / dn, -hs2 / 2.0);
        let gate_pt = interp_point(point1, point2, 1.0 - 14.0 / dn);

        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.m.base.volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, src0, src1);
        draw_thick_line(d, src1, src2);
        let c = ctx.voltage_color(self.m.base.volts[2], hl);
        d.set_color(&c);
        draw_thick_line(d, drn0, drn1);
        draw_thick_line(d, drn1, drn2);
        let c = ctx.voltage_color(self.m.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, gate_pt);

        // The gate arrow points in for an N-channel part and out for a P.
        let arrow = if self.m.pnp == -1 {
            let x = interp_point(gate_pt, point1, 18.0 / dn);
            self.calc_arrow(gate_pt, x, 8.0, 3.0)
        } else {
            self.calc_arrow(point1, gate_pt, 8.0, 3.0)
        };
        d.fill_polygon(&arrow.xpoints, &arrow.ypoints);

        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (r0, r1) = interp_point2(point1, point2, 1.0 - 13.0 / dn, HS);
        let (r2, r3) = interp_point2(point1, point2, 1.0 - 10.0 / dn, HS);
        let mut gate_poly = Polygon::new();
        for p in [r0, r1, r3, r2] {
            gate_poly.add_point(p.x, p.y);
        }
        d.fill_polygon(&gate_poly.xpoints, &gate_poly.ypoints);

        let ids = self.m.ids;
        self.curcount_d = crate::elm::dot_count_add(-ids, self.curcount_d, ctx.s);
        self.curcount_g = crate::elm::dot_count_add(self.gate_current, self.curcount_g, ctx.s);
        self.curcount_s = crate::elm::dot_count_add(
            -self.gate_current - ids,
            self.curcount_s,
            ctx.s,
        );
        if self.curcount_d != 0.0 || self.curcount_s != 0.0 {
            let (cd, cg, cs) = (self.curcount_d, self.curcount_g, self.curcount_s);
            self.draw_dots_range(d, ctx, src0, src1, cs);
            self.draw_dots_range(d, ctx, src1, src2, cs + 8.0);
            self.draw_dots_range(d, ctx, drn0, drn1, -cd);
            self.draw_dots_range(d, ctx, drn1, drn2, -(cd + 8.0));
            self.draw_dots_range(d, ctx, point1, gate_pt, cg);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n < 2 {
            return self.m.edit_info(n);
        }
        None
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        self.m.set_edit_value(n, ei, st);
    }
}

// ===========================================================================
// Varactor
// ===========================================================================

/// `VaractorElm` — a diode whose depletion capacitance is modelled explicitly
/// with a trapezoidal companion model, so a varactor-tuned oscillator works.
pub struct VaractorElm {
    pub d: DiodeElm,
    pub base_capacitance: f64,
    pub capacitance: f64,
    pub cap_current: f64,
    pub comp_resistance: f64,
    /// Voltage across the capacitance at the end of the previous timestep.
    pub capvoltdiff: f64,
    pub volt_source_value: f64,
}

impl VaractorElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore) -> Self {
        VaractorElm {
            d: DiodeElm::new(x, y, models, "default"),
            base_capacitance: 4e-12,
            capacitance: 4e-12,
            cap_current: 0.0,
            comp_resistance: 0.0,
            capvoltdiff: 0.0,
            volt_source_value: 0.0,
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
        let d = DiodeElm::undump(x1, y1, x2, y2, f, toks, models, "default", false)?;
        let capvoltdiff = toks.next_f64().unwrap_or(0.0);
        let base_capacitance = toks.next_f64().unwrap_or(4e-12);
        Some(VaractorElm {
            d,
            base_capacitance,
            capacitance: base_capacitance,
            cap_current: 0.0,
            comp_resistance: 0.0,
            capvoltdiff,
            volt_source_value: 0.0,
        })
    }
}

impl Elm for VaractorElm {
    fn base(&self) -> &crate::elm::Base {
        &self.d.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.d.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Varactor
    }
    fn dump_type(&self) -> i32 {
        176
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.d.dump_with_type(176),
            self.capvoltdiff,
            self.base_capacitance
        )
    }

    fn dump_model(&self) -> Option<String> {
        self.d.dump_model()
    }

    fn non_linear(&self) -> bool {
        true
    }

    /// The diode's own end node plus the capacitance's node.
    fn internal_node_count(&self) -> usize {
        1
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn set_points(&mut self) {
        self.d.set_points();
    }

    fn stamp(&mut self, st: &mut State) {
        self.d.stamp(st);
        let n0 = self.base().nodes[0];
        let n2 = self.base().nodes[2];
        let vs = self.base().volt_source as usize;
        st.stamp_voltage_source_dynamic(n0, n2, vs);
        st.stamp_non_linear(n2);
    }

    fn start_iteration(&mut self, st: &mut State) {
        let c0 = self.base_capacitance;
        if self.capvoltdiff > 0.0 {
            self.capacitance = c0;
        } else {
            let fwdrop = self.d.model.fwdrop;
            if fwdrop != 0.0 {
                self.capacitance = c0 / (1.0 - self.capvoltdiff / fwdrop).powf(0.5);
            } else {
                self.capacitance = c0;
            }
        }
        self.comp_resistance = st.time_step / (2.0 * self.capacitance);
        self.volt_source_value = -self.capvoltdiff - self.cap_current * self.comp_resistance;
    }

    fn do_step(&mut self, st: &mut State) {
        self.d.do_step(st);
        let (n1, n2) = (self.base().nodes[1], self.base().nodes[2]);
        let n0 = self.base().nodes[0];
        let vs = self.base().volt_source as usize;
        st.stamp_resistor(n2, n1, self.comp_resistance);
        st.update_voltage_source(n0, n2, vs, self.volt_source_value);
    }

    fn calculate_current(&mut self, st: &mut State) {
        self.d.calculate_current(st);
        self.base_mut().current += self.cap_current;
    }

    fn set_current(&mut self, _vn: i32, c: f64) {
        // The voltage source this element owns is the capacitance branch.
        self.cap_current = c;
    }

    fn set_node_voltage(&mut self, n: usize, v: f64, st: &mut State) {
        self.base_mut().volts[n] = v;
        self.calculate_current(st);
        self.capvoltdiff = self.base().volts[0] - self.base().volts[1];
    }

    fn reset(&mut self) {
        self.d.reset();
        self.capvoltdiff = 0.0;
    }

    fn step_finished(&mut self, st: &mut State) {
        self.d.step_finished(st);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        self.d.get_info(arr);
        arr[0] = "varactor".to_string();
        arr[5] = format!("C = {}", units::get_unit_text(self.capacitance, "F"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.d.draw_diode(d, ctx);
        let (lead1, lead2) = (self.base().lead1, self.base().lead2);
        const HS: f64 = 8.0;
        let platef = 0.6;
        let (p10, p11) = interp_point2(lead1, lead2, platef, HS);
        let (p20, p21) = interp_point2(lead1, lead2, 1.0, HS);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base().volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, p10, p11);
        let c = ctx.voltage_color(self.base().volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, p20, p21);
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n == 1 {
            return Some(crate::elm::EditInfo::text(
                "Capacitance @ 0V (F)",
                self.base_capacitance,
            ));
        }
        self.d.edit_info(n)
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        if n == 1 {
            self.base_capacitance = ei.value;
            return;
        }
        self.d.set_edit_value(n, ei, st);
    }

    fn shortcut(&self) -> char {
        '\0'
    }
}

// ===========================================================================
// Tunnel diode
// ===========================================================================

/// `TunnelDiodeElm` — a diode with a negative differential resistance region.
///
/// The current is a sum of three terms fitted to the peak/valley points of a
/// real tunnel diode: the forward injection term, the tunnelling term (whose
/// exponential decay is what produces the NDR region) and the ordinary
/// junction term.
pub struct TunnelDiodeElm {
    pub base: crate::elm::Base,
    pub lastvoltdiff: f64,
}

/// `TunnelDiodeElm` model constants.
const TD_PVP: f64 = 0.1;
const TD_PIP: f64 = 4.7e-3;
const TD_PVV: f64 = 0.37;
const TD_PVT: f64 = 0.026;
const TD_PVPP: f64 = 0.525;
const TD_PIV: f64 = 370e-6;

impl TunnelDiodeElm {
    pub fn new(x: i32, y: i32) -> Self {
        TunnelDiodeElm {
            base: crate::elm::Base::at(x, y),
            lastvoltdiff: 0.0,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Self {
        TunnelDiodeElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            lastvoltdiff: 0.0,
        }
    }

    /// `TunnelDiodeElm.limitStep` — the original capped the iteration step at
    /// 1 V and relied on that alone to converge.
    fn limit_step(&self, vnew: f64, vold: f64) -> f64 {
        if vnew > vold + 1.0 {
            return vold + 1.0;
        }
        if vnew < vold - 1.0 {
            return vold - 1.0;
        }
        vnew
    }

    fn current_at(voltdiff: f64) -> f64 {
        let i0 = TD_PIV * (-TD_PVV).exp();
        TD_PIP * (-TD_PVPP / TD_PVT).exp() * ((voltdiff / TD_PVT).exp() - 1.0)
            + TD_PIP * (voltdiff / TD_PVP) * (1.0 - voltdiff / TD_PVP).exp()
            + TD_PIV * (voltdiff - TD_PVV).exp()
            - i0
    }

    fn geq_at(voltdiff: f64) -> f64 {
        TD_PIP * (-TD_PVPP / TD_PVT).exp() * (voltdiff / TD_PVT).exp() / TD_PVT
            + TD_PIP * (1.0 - voltdiff / TD_PVP).exp() / TD_PVP
            - (1.0 - voltdiff / TD_PVP).exp() * TD_PIP * voltdiff / (TD_PVP * TD_PVP)
            + (voltdiff - TD_PVV).exp() * TD_PIV
    }
}

impl Elm for TunnelDiodeElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::TunnelDiode
    }
    fn dump_type(&self) -> i32 {
        175
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(16);
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_non_linear(n0);
        st.stamp_non_linear(n1);
    }

    fn do_step(&mut self, st: &mut State) {
        let voltdiff = self.base.volts[0] - self.base.volts[1];
        if (voltdiff - self.lastvoltdiff).abs() > 0.01 {
            st.converged = false;
        }
        let voltdiff = self.limit_step(voltdiff, self.lastvoltdiff);
        self.lastvoltdiff = voltdiff;

        let geq = Self::geq_at(voltdiff);
        let nc = Self::current_at(voltdiff) - geq * voltdiff;
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_conductance(n0, n1, geq);
        st.stamp_current_source(n0, n1, nc);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let voltdiff = self.base.volts[0] - self.base.volts[1];
        self.base.current = Self::current_at(voltdiff);
    }

    fn reset(&mut self) {
        self.lastvoltdiff = 0.0;
        for v in self.base.volts.iter_mut() {
            *v = 0.0;
        }
        self.base.curcount = 0.0;
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "tunnel diode".to_string();
        arr[1] = format!("I = {}", units::get_current_text(self.get_current()));
        arr[2] = format!("Vd = {}", units::get_voltage_text(self.get_voltage_diff()));
        arr[3] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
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
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(v1, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (pa0, pa1) = interp_point2(lead1, lead2, 0.0, HS);
        d.fill_polygon(&[pa0.x, pa1.x, lead2.x], &[pa0.y, pa1.y, lead2.y]);
        let c = ctx.voltage_color(v2, hl);
        d.set_color(&c);
        let (c0, c1) = interp_point2(lead1, lead2, 1.0, HS);
        let (c2, c3) = interp_point2(lead1, lead2, 0.8, HS);
        draw_thick_line(d, c0, c1);
        draw_thick_line(d, c2, c0);
        draw_thick_line(d, c3, c1);
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }
}

// ===========================================================================
// SCR / DIAC / TRIAC
// ===========================================================================

/// `SCRElm.FLAG_GATE_FIX`.
pub const SCR_FLAG_GATE_FIX: i32 = 1;

/// `SCRElm` — a silicon-controlled rectifier.
///
/// Node map: 0 = anode, 1 = cathode, 2 = gate, 3 = internal node. The anode to
/// internal node path is a switched resistor (the latch), the internal node to
/// cathode path is a diode, and the gate is a fixed resistor to the cathode.
/// The latch switches on when the anode current exceeds `trigger_i` and off
/// when it falls below `holding_i`.
pub struct SCRElm {
    pub base: crate::elm::Base,
    pub diode: Diode,
    pub ia: f64,
    pub ic: f64,
    pub ig: f64,
    pub curcount_a: f64,
    pub curcount_c: f64,
    pub curcount_g: f64,
    pub lastvac: f64,
    pub lastvag: f64,
    pub gresistance: f64,
    pub trigger_i: f64,
    pub holding_i: f64,
    pub aresistance: f64,
    /// Where the gate post lands; it is not a construction point.
    pub gate: [Point; 2],
    /// The grid pitch the original reached through `sim.gridSize`.
    pub grid_size: i32,
}

impl SCRElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = SCRElm {
            base: crate::elm::Base::at(x, y),
            diode: Diode::new(),
            ia: 0.0,
            ic: 0.0,
            ig: 0.0,
            curcount_a: 0.0,
            curcount_c: 0.0,
            curcount_g: 0.0,
            lastvac: 0.0,
            lastvag: 0.0,
            gresistance: 50.0,
            holding_i: 0.0082,
            trigger_i: 0.01,
            aresistance: 0.0,
            gate: [Point::new(0, 0), Point::new(0, 0)],
            grid_size: 16,
        };
        e.base.flags |= SCR_FLAG_GATE_FIX;
        e
    }

    #[allow(clippy::too_many_arguments)] // x1..f, tokens, grid, models
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        grid_size: i32,
        models: &mut ModelStore,
    ) -> Self {
        let mut e = SCRElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.grid_size = grid_size;
        e.lastvac = toks.next_f64().unwrap_or(0.0);
        e.lastvag = toks.next_f64().unwrap_or(0.0);
        e.base.volts = vec![0.0, -e.lastvac, -e.lastvag, 0.0];
        e.trigger_i = toks.next_f64().unwrap_or(0.01);
        e.holding_i = toks.next_f64().unwrap_or(0.0082);
        e.gresistance = toks.next_f64().unwrap_or(50.0);
        e.setup(models);
        e.set_points();
        e
    }

    fn setup(&mut self, models: &mut ModelStore) {
        let dm = models.get_default_diode();
        self.diode.setup(&dm);
    }

    pub fn apply_gate_fix(&self) -> bool {
        self.base.flags & SCR_FLAG_GATE_FIX != 0
    }
}

impl Elm for SCRElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Scr
    }
    fn dump_type(&self) -> i32 {
        177
    }

    fn dump(&self) -> String {
        let (a, c, g) = (self.base.volts[0], self.base.volts[1], self.base.volts[2]);
        format!(
            "{} {} {} {} {} {}",
            self.dump_base(),
            a - c,
            a - g,
            self.trigger_i,
            self.holding_i,
            self.gresistance
        )
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn post_count(&self) -> usize {
        3
    }

    fn internal_node_count(&self) -> usize {
        1
    }

    fn post(&self, n: usize) -> Point {
        match n {
            0 => self.base.point1,
            1 => self.base.point2,
            _ => self.gate[1],
        }
    }

    fn set_points(&mut self) {
        self.base_set_points();
        let dx = self.base.dx;
        let dy = self.base.dy;
        let mut dir;
        if dx.abs() > dy.abs() {
            dir = -isign(dx) * isign(dy);
            if self.apply_gate_fix() {
                self.base.dn = dx.abs() as f64;
            }
            self.base.point2.y = self.base.point1.y;
        } else {
            dir = isign(dy) * isign(dx);
            if self.apply_gate_fix() {
                self.base.dn = dy.abs() as f64;
            }
            self.base.point2.x = self.base.point1.x;
        }
        if dir == 0 {
            dir = 1;
        }
        self.calc_leads(16);
        let (lead2, point2) = (self.base.lead2, self.base.point2);
        let leadlen = (self.base.dn - 16.0) / 2.0;
        let mut gatelen = self.grid_size as f64;
        gatelen += leadlen % self.grid_size as f64;
        self.gate = [Point::new(0, 0), Point::new(0, 0)];
        if leadlen < gatelen {
            let (x, y) = (self.base.x, self.base.y);
            self.base.x2 = x;
            self.base.y2 = y;
            self.base.point2 = Point::new(x, y);
            return;
        }
        self.gate[0] = crate::geom::interp_point_offset(
            lead2,
            point2,
            gatelen / leadlen,
            gatelen * dir as f64,
        );
        self.gate[1] = crate::geom::interp_point_offset(
            lead2,
            point2,
            gatelen / leadlen,
            self.grid_size as f64 * 2.0 * dir as f64,
        );
        self.gate[1].x = snap_grid(self.gate[1].x, self.grid_size);
        self.gate[1].y = snap_grid(self.gate[1].y, self.grid_size);
    }

    fn stamp(&mut self, st: &mut State) {
        let (a, c, g, i) = (
            self.base.nodes[0],
            self.base.nodes[1],
            self.base.nodes[2],
            self.base.nodes[3],
        );
        for n in [a, c, g, i] {
            st.stamp_non_linear(n);
        }
        st.stamp_resistor(g, c, self.gresistance);
        self.diode.stamp(i, c, st);
    }

    fn do_step(&mut self, st: &mut State) {
        let vac = self.base.volts[0] - self.base.volts[1];
        let vag = self.base.volts[0] - self.base.volts[2];
        if (vac - self.lastvac).abs() > 0.01 || (vag - self.lastvag).abs() > 0.01 {
            st.converged = false;
        }
        self.lastvac = vac;
        self.lastvag = vag;
        let vin = self.base.volts[3];
        let vc = self.base.volts[1];
        self.diode.do_step(vin - vc, st);

        let icmult = 1.0 / self.trigger_i;
        let iamult = 1.0 / self.holding_i - icmult;
        self.aresistance = if -icmult * self.ic + self.ia * iamult > 1.0 {
            0.0105
        } else {
            10e5
        };
        let (a, i) = (self.base.nodes[0], self.base.nodes[3]);
        st.stamp_resistor(a, i, self.aresistance);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let vg = self.base.volts[2];
        let vc = self.base.volts[1];
        let va = self.base.volts[0];
        let vi = self.base.volts[3];
        self.ig = (vg - vc) / self.gresistance;
        self.ia = (va - vi) / self.aresistance;
        self.ic = -self.ig - self.ia;
    }

    fn reset(&mut self) {
        for v in self.base.volts.iter_mut() {
            *v = 0.0;
        }
        self.diode.reset();
        self.lastvag = 0.0;
        self.lastvac = 0.0;
        self.curcount_a = 0.0;
        self.curcount_c = 0.0;
        self.curcount_g = 0.0;
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        match n {
            0 => -self.ia,
            1 => -self.ic,
            _ => -self.ig,
        }
    }

    fn get_power(&self) -> f64 {
        (self.base.volts[0] - self.base.volts[2]) * self.ia
            + (self.base.volts[1] - self.base.volts[2]) * self.ic
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "SCR".to_string();
        let vac = self.base.volts[0] - self.base.volts[1];
        let vag = self.base.volts[0] - self.base.volts[2];
        let vgc = self.base.volts[2] - self.base.volts[1];
        arr[1] = format!("Ia = {}", units::get_current_text(self.ia));
        arr[2] = format!("Ig = {}", units::get_current_text(self.ig));
        arr[3] = format!("Vac = {}", units::get_voltage_text(vac));
        arr[4] = format!("Vag = {}", units::get_voltage_text(vag));
        arr[5] = format!("Vgc = {}", units::get_voltage_text(vgc));
        arr[6] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        const HS: f64 = 8.0;
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox_pts(point1, point2, HS);
        self.adjust_bbox_pts(self.gate[0], self.gate[1]);
        let (v1, v2, vg) = (self.base.volts[0], self.base.volts[1], self.base.volts[2]);
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        let lead1 = self.base.lead1;
        let lead2 = self.base.lead2;
        let c = ctx.voltage_color(v1, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (pa0, pa1) = interp_point2(lead1, lead2, 0.0, HS);
        d.fill_polygon(&[pa0.x, pa1.x, lead2.x], &[pa0.y, pa1.y, lead2.y]);

        let c = ctx.voltage_color(vg, hl);
        d.set_color(&c);
        draw_thick_line(d, lead2, self.gate[0]);
        draw_thick_line(d, self.gate[0], self.gate[1]);

        let c = ctx.voltage_color(v2, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (c0, c1) = interp_point2(lead1, lead2, 1.0, HS);
        draw_thick_line(d, c0, c1);

        let (ia, ic, ig) = (self.ia, self.ic, self.ig);
        self.curcount_a = crate::elm::dot_count_add(ia, self.curcount_a, ctx.s);
        self.curcount_c = crate::elm::dot_count_add(ic, self.curcount_c, ctx.s);
        self.curcount_g = crate::elm::dot_count_add(ig, self.curcount_g, ctx.s);
        if !ctx.is_dragging() {
            let (ca, cc, cg) = (self.curcount_a, self.curcount_c, self.curcount_g);
            self.draw_dots_range(d, ctx, point1, lead2, ca);
            self.draw_dots_range(d, ctx, point2, lead2, cc);
            self.draw_dots_range(d, ctx, self.gate[1], self.gate[0], cg);
            let gap = crate::geom::distance(self.gate[1], self.gate[0]);
            self.draw_dots_range(d, ctx, self.gate[0], lead2, cg + gap);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Trigger Current (A)",
                self.trigger_i,
            )),
            1 => Some(crate::elm::EditInfo::text(
                "Holding Current (A)",
                self.holding_i,
            )),
            2 => Some(crate::elm::EditInfo::text(
                "Gate Resistance (ohms)",
                self.gresistance,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 && ei.value > 0.0 {
            self.trigger_i = ei.value;
        }
        if n == 1 && ei.value > 0.0 {
            self.holding_i = ei.value;
        }
        if n == 2 && ei.value > 0.0 {
            self.gresistance = ei.value;
        }
    }
}

/// `CirSim.snapGrid` — `(x+gridRound) & gridMask` with `gridRound = gridSize/2`
/// and `gridMask = ~(gridSize-1)`.
pub fn snap_grid(x: i32, grid_size: i32) -> i32 {
    if grid_size <= 0 || (grid_size & (grid_size - 1)) != 0 {
        return x;
    }
    (x + grid_size / 2) & !(grid_size - 1)
}

/// `DiacElm` — a bidirectional trigger diode.
///
/// Two anti-parallel diodes between the two internal nodes and the terminals
/// block until |V| exceeds `breakdown`, at which point the two switched
/// resistors drop to `onresistance`.
pub struct DiacElm {
    pub base: crate::elm::Base,
    pub onresistance: f64,
    pub offresistance: f64,
    pub breakdown: f64,
    pub holdcurrent: f64,
    pub state: bool,
    pub diode1: Diode,
    pub diode2: Diode,
}

impl DiacElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = DiacElm {
            base: crate::elm::Base::at(x, y),
            onresistance: 500.0,
            offresistance: 1e8,
            breakdown: 30.0,
            holdcurrent: 0.01,
            state: false,
            diode1: Diode::new(),
            diode2: Diode::new(),
        };
        e.create_diodes();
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
    ) -> Self {
        let mut e = DiacElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.onresistance = toks.next_f64().unwrap_or(500.0);
        e.offresistance = toks.next_f64().unwrap_or(1e8);
        e.breakdown = toks.next_f64().unwrap_or(30.0);
        e.holdcurrent = toks.next_f64().unwrap_or(0.01);
        e.create_diodes_in(models);
        e
    }

    fn create_diodes(&mut self) {
        let dm = crate::models::ModelStore::new().get_default_diode();
        self.diode1.setup(&dm);
        self.diode2.setup(&dm);
    }

    fn create_diodes_in(&mut self, models: &mut ModelStore) {
        let dm = models.get_default_diode();
        self.diode1.setup(&dm);
        self.diode2.setup(&dm);
    }
}

impl Elm for DiacElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Diac
    }
    fn dump_type(&self) -> i32 {
        203
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.dump_base(),
            self.onresistance,
            self.offresistance,
            self.breakdown,
            self.holdcurrent
        )
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn internal_node_count(&self) -> usize {
        2
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(16);
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1, n2, n3) = (
            self.base.nodes[0],
            self.base.nodes[1],
            self.base.nodes[2],
            self.base.nodes[3],
        );
        st.stamp_non_linear(n0);
        st.stamp_non_linear(n1);
        self.diode1.stamp(n2, n1, st);
        self.diode2.stamp(n1, n3, st);
    }

    fn start_iteration(&mut self, _st: &mut State) {
        let vd = self.base.volts[0] - self.base.volts[1];
        if self.base.current.abs() < self.holdcurrent {
            self.state = false;
        }
        if vd.abs() > self.breakdown {
            self.state = true;
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let r = if self.state {
            self.onresistance
        } else {
            self.offresistance
        };
        let (n0, n1, n2, n3) = (
            self.base.nodes[0],
            self.base.nodes[1],
            self.base.nodes[2],
            self.base.nodes[3],
        );
        st.stamp_resistor(n0, n2, r);
        st.stamp_resistor(n0, n3, r);
        let (v2, v3) = (self.base.volts[2], self.base.volts[3]);
        self.diode1.do_step(v2 - self.base.volts[1], st);
        self.diode2.do_step(self.base.volts[1] - v3, st);
        let _ = n1;
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let r = if self.state {
            self.onresistance
        } else {
            self.offresistance
        };
        self.base.current = (self.base.volts[0] - self.base.volts[2]) / r
            + (self.base.volts[0] - self.base.volts[3]) / r;
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "DIAC".to_string();
        crate::elm::basic_info(self, arr);
        arr[3] = if self.state { "on" } else { "off" }.to_string();
        arr[4] = format!(
            "Ron = {}",
            units::get_unit_text(self.onresistance, units::OHM_STRING)
        );
        arr[5] = format!(
            "Roff = {}",
            units::get_unit_text(self.offresistance, units::OHM_STRING)
        );
        arr[6] = format!("Vbrkdn = {}", units::get_unit_text(self.breakdown, "V"));
        arr[7] = format!("Ihold = {}", units::get_unit_text(self.holdcurrent, "A"));
        arr[8] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2, lead1, lead2) = (
            self.base.point1,
            self.base.point2,
            self.base.lead1,
            self.base.lead2,
        );
        self.set_bbox_pts(point1, point2, 6.0);
        let (v1, v2) = (self.base.volts[0], self.base.volts[1]);
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(v1, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (p10, p11) = interp_point2(lead1, lead2, 0.0, 16.0);
        draw_thick_line(d, p10, p11);
        let c = ctx.voltage_color(v2, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (p20, p21) = interp_point2(lead1, lead2, 1.0, 16.0);
        draw_thick_line(d, p20, p21);
        for i in 0..2 {
            let sgn = -1.0 + i as f64 * 2.0;
            let p1 = crate::geom::interp_point_offset(lead1, lead2, i as f64, 8.0 * sgn);
            let p2 = crate::geom::interp_point_offset(lead1, lead2, 1.0 - i as f64, 16.0 * sgn);
            let p3 = crate::geom::interp_point_offset(lead1, lead2, 1.0 - i as f64, 0.0);
            let c = if i == 0 {
                ctx.voltage_color(v1, hl)
            } else {
                ctx.voltage_color(v2, hl)
            };
            d.set_color(&c);
            if let Some(c) = ctx.power_color(self.get_power(), hl) {
                d.set_color(&c);
            }
            d.fill_polygon(&[p1.x, p2.x, p3.x], &[p1.y, p2.y, p3.y]);
        }
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "On resistance (ohms)",
                self.onresistance,
            )),
            1 => Some(crate::elm::EditInfo::text(
                "Off resistance (ohms)",
                self.offresistance,
            )),
            2 => Some(crate::elm::EditInfo::text(
                "Breakdown voltage (volts)",
                self.breakdown,
            )),
            3 => Some(crate::elm::EditInfo::text(
                "Hold current (amps)",
                self.holdcurrent,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if ei.value <= 0.0 {
            return;
        }
        match n {
            0 => self.onresistance = ei.value,
            1 => self.offresistance = ei.value,
            2 => self.breakdown = ei.value,
            3 => self.holdcurrent = ei.value,
            _ => {}
        }
    }
}

/// `TriacElm` — a bidirectional thyristor.
///
/// Node map: 1 = MT1, 0 = MT2, 2 = gate, 3 = the node between the two
/// back-to-back diodes. `MT1` is node 1 (not 0) so that MT1 sits at the bottom
/// when the element is drawn bottom to top, as in the original.
pub struct TriacElm {
    pub base: crate::elm::Base,
    pub diode03: Diode,
    pub diode30: Diode,
    pub state: bool,
    pub i1: f64,
    pub i2: f64,
    pub ig: f64,
    pub curcount_1: f64,
    pub curcount_2: f64,
    pub curcount_g: f64,
    pub cresistance: f64,
    pub trigger_i: f64,
    pub holding_i: f64,
    pub aresistance: f64,
    pub gate: [Point; 2],
    pub grid_size: i32,
}

impl TriacElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = TriacElm {
            base: crate::elm::Base::at(x, y),
            diode03: Diode::new(),
            diode30: Diode::new(),
            state: false,
            i1: 0.0,
            i2: 0.0,
            ig: 0.0,
            curcount_1: 0.0,
            curcount_2: 0.0,
            curcount_g: 0.0,
            cresistance: 100.0,
            trigger_i: 0.01,
            holding_i: 0.0082,
            aresistance: 0.0,
            gate: [Point::new(0, 0), Point::new(0, 0)],
            grid_size: 16,
        };
        e.setup_diodes();
        e
    }

    #[allow(clippy::too_many_arguments)] // x1..f, tokens, grid, models
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        grid_size: i32,
        models: &mut ModelStore,
    ) -> Self {
        let mut e = TriacElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.grid_size = grid_size;
        e.trigger_i = toks.next_f64().unwrap_or(0.01);
        e.holding_i = toks.next_f64().unwrap_or(0.0082);
        e.cresistance = toks.next_f64().unwrap_or(100.0);
        e.state = toks
            .next()
            .map(|t| t.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let dm = models.get_default_diode();
        e.diode03.setup(&dm);
        e.diode30.setup(&dm);
        e.set_points();
        e
    }

    fn setup_diodes(&mut self) {
        let dm = crate::models::ModelStore::new().get_default_diode();
        self.diode03.setup(&dm);
        self.diode30.setup(&dm);
    }
}

impl Elm for TriacElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Triac
    }
    fn dump_type(&self) -> i32 {
        206
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.dump_base(),
            self.trigger_i,
            self.holding_i,
            self.cresistance,
            self.state
        )
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn post_count(&self) -> usize {
        3
    }

    fn internal_node_count(&self) -> usize {
        1
    }

    fn post(&self, n: usize) -> Point {
        match n {
            0 => self.base.point1,
            1 => self.base.point2,
            _ => self.gate[1],
        }
    }

    fn set_points(&mut self) {
        self.base_set_points();
        let dx = self.base.dx;
        let dy = self.base.dy;
        let dir;
        if dx.abs() > dy.abs() {
            dir = -isign(dx) * isign(dy);
            self.base.dn = dx.abs() as f64;
            self.base.point2.y = self.base.point1.y;
        } else {
            dir = isign(dy) * isign(dx);
            self.base.dn = dy.abs() as f64;
            self.base.point2.x = self.base.point1.x;
        }
        let dir = if dir == 0 { 1 } else { dir };
        self.calc_leads(16);
        let (lead2, point2) = (self.base.lead2, self.base.point2);
        let leadlen = (self.base.dn - 16.0) / 2.0;
        let mut gatelen = self.grid_size as f64;
        gatelen += leadlen % self.grid_size as f64;
        self.gate = [Point::new(0, 0), Point::new(0, 0)];
        if leadlen < gatelen {
            let (x, y) = (self.base.x, self.base.y);
            self.base.x2 = x;
            self.base.y2 = y;
            self.base.point2 = Point::new(x, y);
            return;
        }
        self.gate[0] = crate::geom::interp_point_offset(
            lead2,
            point2,
            gatelen / leadlen,
            gatelen * dir as f64,
        );
        self.gate[1] = crate::geom::interp_point_offset(
            lead2,
            point2,
            gatelen / leadlen,
            self.grid_size as f64 * 2.0 * dir as f64,
        );
    }

    fn stamp(&mut self, st: &mut State) {
        let (mt1, mt2, g, mi) = (
            self.base.nodes[1],
            self.base.nodes[0],
            self.base.nodes[2],
            self.base.nodes[3],
        );
        for n in [mt1, mt2, g, mi] {
            st.stamp_non_linear(n);
        }
        st.stamp_resistor(g, mt1, self.cresistance);
        self.diode03.stamp(mt2, mi, st);
        self.diode30.stamp(mi, mt2, st);
    }

    fn start_iteration(&mut self, _st: &mut State) {
        if self.i2.abs() < self.holding_i {
            self.state = false;
        }
        if self.ig.abs() > self.trigger_i {
            self.state = true;
        }
        self.aresistance = if self.state { 0.01 } else { 10e5 };
    }

    fn do_step(&mut self, st: &mut State) {
        let (mt1, mi) = (self.base.nodes[1], self.base.nodes[3]);
        let (v0, v3) = (self.base.volts[0], self.base.volts[3]);
        self.diode03.do_step(v0 - v3, st);
        self.diode30.do_step(v3 - v0, st);
        st.stamp_resistor(mi, mt1, self.aresistance);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let v1 = self.base.volts[1];
        let v2 = self.base.volts[2];
        let v3 = self.base.volts[3];
        self.i2 = (v3 - v1) / self.aresistance;
        self.ig = -(v1 - v2) / self.cresistance;
        self.i1 = -self.i2 - self.ig;
    }

    fn reset(&mut self) {
        for v in self.base.volts.iter_mut() {
            *v = 0.0;
        }
        self.diode03.reset();
        self.diode30.reset();
        self.curcount_1 = 0.0;
        self.curcount_2 = 0.0;
        self.curcount_g = 0.0;
    }

    fn get_current(&self) -> f64 {
        self.i2
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0] - self.base.volts[1]
    }

    fn get_power(&self) -> f64 {
        (self.base.volts[0] - self.base.volts[1]) * self.i2
            + (self.base.volts[2] - self.base.volts[1]) * self.ig
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        match n {
            0 => -self.i2,
            1 => -self.i1,
            _ => -self.ig,
        }
    }

    fn can_view_in_scope(&self) -> bool {
        true
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "TRIAC".to_string();
        arr[1] = if self.state { "on" } else { "off" }.to_string();
        arr[2] = format!(
            "Vmt2mt1 = {}",
            units::get_voltage_text(self.base.volts[0] - self.base.volts[1])
        );
        arr[3] = format!("Imt1 = {}", units::get_current_text(self.i1));
        arr[4] = format!("Imt2 = {}", units::get_current_text(self.i2));
        arr[5] = format!("Ig = {}", units::get_current_text(self.ig));
        arr[6] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2, lead1, lead2) = (
            self.base.point1,
            self.base.point2,
            self.base.lead1,
            self.base.lead2,
        );
        self.set_bbox_pts(point1, point2, 6.0);
        self.adjust_bbox_pts(self.gate[0], self.gate[1]);
        let (v0, v1, vg) = (self.base.volts[0], self.base.volts[1], self.base.volts[2]);
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(v0, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (p10, p11) = interp_point2(lead1, lead2, 0.0, 16.0);
        draw_thick_line(d, p10, p11);
        let c = ctx.voltage_color(v1, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (p20, p21) = interp_point2(lead1, lead2, 1.0, 16.0);
        draw_thick_line(d, p20, p21);
        for i in 0..2 {
            let sgn = -1.0 + i as f64 * 2.0;
            let p1 = crate::geom::interp_point_offset(lead1, lead2, i as f64, 8.0 * sgn);
            let p2 = crate::geom::interp_point_offset(lead1, lead2, 1.0 - i as f64, 16.0 * sgn);
            let p3 = crate::geom::interp_point_offset(lead1, lead2, 1.0 - i as f64, 0.0);
            let c = if i == 0 {
                ctx.voltage_color(v0, hl)
            } else {
                ctx.voltage_color(v1, hl)
            };
            d.set_color(&c);
            if let Some(c) = ctx.power_color(self.get_power(), hl) {
                d.set_color(&c);
            }
            d.fill_polygon(&[p1.x, p2.x, p3.x], &[p1.y, p2.y, p3.y]);
        }
        let c = ctx.voltage_color(vg, hl);
        d.set_color(&c);
        draw_thick_line(d, lead2, self.gate[0]);
        draw_thick_line(d, self.gate[0], self.gate[1]);

        let (i1, i2, ig) = (self.i1, self.i2, self.ig);
        self.curcount_1 = crate::elm::dot_count_add(i1, self.curcount_1, ctx.s);
        self.curcount_2 = crate::elm::dot_count_add(i2, self.curcount_2, ctx.s);
        self.curcount_g = crate::elm::dot_count_add(ig, self.curcount_g, ctx.s);
        if !ctx.is_dragging() {
            let (c1, c2, cg) = (self.curcount_1, self.curcount_2, self.curcount_g);
            self.draw_dots_range(d, ctx, point1, lead2, c2);
            self.draw_dots_range(d, ctx, point2, lead2, c1);
            self.draw_dots_range(d, ctx, self.gate[1], self.gate[0], cg);
            let gap = crate::geom::distance(self.gate[1], self.gate[0]);
            self.draw_dots_range(d, ctx, self.gate[0], lead2, cg + gap);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Trigger Current (A)",
                self.trigger_i,
            )),
            1 => Some(crate::elm::EditInfo::text(
                "Holding Current (A)",
                self.holding_i,
            )),
            2 => Some(crate::elm::EditInfo::text(
                "Gate-MT1 Resistance (ohms)",
                self.cresistance,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if ei.value <= 0.0 {
            return;
        }
        match n {
            0 => self.trigger_i = ei.value,
            1 => self.holding_i = ei.value,
            2 => self.cresistance = ei.value,
            _ => {}
        }
    }
}

// ===========================================================================
// Vacuum triode
// ===========================================================================

/// `TriodeElm` — a vacuum tube.
///
/// Nodes are 0 = plate, 1 = grid, 2 = cathode. The plate current follows the
/// three-halves power law `Id = (vgk + vpk/mu)^1.5 / kg1`, with a 6 kΩ
/// grid-cathode conductance once the grid is positive.
pub struct TriodeElm {
    pub base: crate::elm::Base,
    pub mu: f64,
    pub kg1: f64,
    pub curcountp: f64,
    pub curcountc: f64,
    pub curcountg: f64,
    pub currentp: f64,
    pub currentg: f64,
    pub currentc: f64,
    pub lastv0: f64,
    pub lastv1: f64,
    pub lastv2: f64,
    /// Geometry, kept because the posts are not the construction points.
    pub plate: [Point; 4],
    pub grid: [Point; 8],
    pub cath: [Point; 4],
    pub midgrid: Point,
    pub midcath: Point,
}

/// `TriodeElm.gridCurrentR`.
pub const TRIODE_GRID_CURRENT_R: f64 = 6000.0;

impl TriodeElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = TriodeElm {
            base: crate::elm::Base::at(x, y),
            mu: 93.0,
            kg1: 680.0,
            curcountp: 0.0,
            curcountc: 0.0,
            curcountg: 0.0,
            currentp: 0.0,
            currentg: 0.0,
            currentc: 0.0,
            lastv0: 0.0,
            lastv1: 0.0,
            lastv2: 0.0,
            plate: [Point::new(0, 0); 4],
            grid: [Point::new(0, 0); 8],
            cath: [Point::new(0, 0); 4],
            midgrid: Point::new(0, 0),
            midcath: Point::new(0, 0),
        };
        e.base.no_diagonal = true;
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = TriodeElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.mu = toks.next_f64().unwrap_or(93.0);
        e.kg1 = toks.next_f64().unwrap_or(680.0);
        e
    }
}

impl Elm for TriodeElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Triode
    }
    fn dump_type(&self) -> i32 {
        173
    }

    fn dump(&self) -> String {
        format!("{} {} {}", self.dump_base(), self.mu, self.kg1)
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn post_count(&self) -> usize {
        3
    }

    fn post(&self, n: usize) -> Point {
        match n {
            0 => self.plate[0],
            1 => self.grid[0],
            _ => self.cath[0],
        }
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.base.no_diagonal = true;
        let (point1, point2) = (self.base.point1, self.base.point2);
        let dn = self.base.dn;
        if dn == 0.0 {
            return;
        }
        let nearw = 8.0;
        let farw = 32.0;
        let platew = 18.0;
        let circler = 24.0;

        self.grid[0] = point1;
        let (plate1, _) = interp_point2(point1, point2, 1.0, nearw);
        let (plate0, _) = interp_point2(point1, point2, 1.0, farw);
        self.plate[1] = plate1;
        self.plate[0] = plate0;
        let (plate2, plate3) = interp_point2(point2, plate1, 1.0, platew);
        self.plate[2] = plate2;
        self.plate[3] = plate3;

        let (grid1, _) = interp_point2(point1, point2, (dn - circler) / dn, 0.0);
        self.grid[1] = grid1;
        for i in 0..3 {
            let (g2, _) = interp_point2(grid1, point2, (i * 3 + 1) as f64 / 4.5, 0.0);
            let (g3, _) = interp_point2(grid1, point2, (i * 3 + 2) as f64 / 4.5, 0.0);
            self.grid[2 + i * 2] = g2;
            self.grid[3 + i * 2] = g3;
        }
        self.midgrid = point2;

        let cathw = 16.0;
        self.midcath = crate::geom::interp_point_offset(point1, point2, 1.0, -nearw);
        let (cath1, cath2) = interp_point2(point2, plate1, -1.0, cathw);
        self.cath[1] = cath1;
        self.cath[2] = cath2;
        self.cath[3] = crate::geom::interp_point_offset(point2, plate1, -1.2, -cathw);
        self.cath[0] =
            crate::geom::interp_point_offset(point2, plate1, -farw / nearw, cathw);
    }

    fn stamp(&mut self, st: &mut State) {
        for i in 0..3 {
            let n = self.base.nodes[i];
            st.stamp_non_linear(n);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let mut vs = [
            self.base.volts[0],
            self.base.volts[1],
            self.base.volts[2],
        ];
        if vs[1] > self.lastv1 + 0.5 {
            vs[1] = self.lastv1 + 0.5;
        }
        if vs[1] < self.lastv1 - 0.5 {
            vs[1] = self.lastv1 - 0.5;
        }
        if vs[2] > self.lastv2 + 0.5 {
            vs[2] = self.lastv2 + 0.5;
        }
        if vs[2] < self.lastv2 - 0.5 {
            vs[2] = self.lastv2 - 0.5;
        }
        let vgk = vs[1] - vs[2];
        let vpk = vs[0] - vs[2];
        if (self.lastv0 - vs[0]).abs() > 0.01
            || (self.lastv1 - vs[1]).abs() > 0.01
            || (self.lastv2 - vs[2]).abs() > 0.01
        {
            st.converged = false;
        }
        self.lastv0 = vs[0];
        self.lastv1 = vs[1];
        self.lastv2 = vs[2];

        let ival = vgk + vpk / self.mu;
        self.currentg = 0.0;
        let (ng, nc, np) = (
            self.base.nodes[1],
            self.base.nodes[2],
            self.base.nodes[0],
        );
        if vgk > 0.01 {
            st.stamp_resistor(ng, nc, TRIODE_GRID_CURRENT_R);
            self.currentg = vgk / TRIODE_GRID_CURRENT_R;
        } else {
            // Avoid a singular matrix when the grid draws no current.
            st.stamp_resistor(ng, nc, 1e8);
        }
        let (ids, gds, gm) = if ival < 0.0 {
            // Should be all zero, but that causes a singular matrix, so treat
            // it as a large resistor instead.
            (vpk * 1e-8, 1e-8, 0.0)
        } else {
            let i = ival.powf(1.5) / self.kg1;
            // gm = dids/dvgk; gds = dids/dvpk.
            let q = 1.5 * ival.sqrt() / self.kg1;
            (i, q, q / self.mu)
        };
        self.currentp = ids;
        self.currentc = ids + self.currentg;

        let rs = -ids + gds * vpk + gm * vgk;
        st.stamp_matrix(np, np, gds);
        st.stamp_matrix(np, nc, -gds - gm);
        st.stamp_matrix(np, ng, gm);
        st.stamp_matrix(nc, np, -gds);
        st.stamp_matrix(nc, nc, gds + gm);
        st.stamp_matrix(nc, ng, -gm);
        st.stamp_right_side(np, rs);
        st.stamp_right_side(nc, -rs);
    }

    fn reset(&mut self) {
        for v in self.base.volts.iter_mut() {
            *v = 0.0;
        }
        self.base.curcount = 0.0;
        self.lastv0 = 0.0;
        self.lastv1 = 0.0;
        self.lastv2 = 0.0;
    }

    fn get_current(&self) -> f64 {
        self.currentc
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0] - self.base.volts[2]
    }

    fn get_power(&self) -> f64 {
        (self.base.volts[0] - self.base.volts[2]) * self.currentc
            + (self.base.volts[1] - self.base.volts[2]) * self.currentg
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        match n {
            2 => self.currentc,
            0 => -self.currentp,
            _ => -self.currentg,
        }
    }

    /// The grid is not connected to the other terminals.
    fn connection(&self, n1: usize, n2: usize) -> bool {
        !(n1 == 1 || n2 == 1)
    }

    fn can_view_in_scope(&self) -> bool {
        true
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "triode".to_string();
        let vac = self.base.volts[0] - self.base.volts[2];
        let vgc = self.base.volts[1] - self.base.volts[2];
        let vag = self.base.volts[0] - self.base.volts[1];
        arr[1] = format!("Vac = {}", units::get_voltage_text(vac));
        arr[2] = format!("Vgc = {}", units::get_voltage_text(vgc));
        arr[3] = format!("Vag = {}", units::get_voltage_text(vag));
        arr[4] = format!("Ic = {}", units::get_unit_text(self.currentc, "A"));
        arr[5] = format!("Ig = {}", units::get_unit_text(self.currentg, "A"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let circler = 24.0;
        let point2 = self.base.point2;
        let hl = self.needs_highlight(ctx);
        d.set_color(&crate::color::Color::GRAY);
        draw_thick_circle(d, point2.x as f64, point2.y as f64, circler);
        self.set_bbox_pts(self.base.point1, self.plate[0], 16.0);
        self.adjust_bbox(
            self.cath[0].x.min(self.cath[1].x),
            self.cath[0].y.min(self.cath[1].y),
            point2.x + circler as i32,
            point2.y + circler as i32,
        );

        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(
            self.currentp * (self.base.volts[0] - self.base.volts[2]),
            hl,
        ) {
            d.set_color(&c);
        }
        draw_thick_line(d, self.plate[0], self.plate[1]);
        draw_thick_line(d, self.plate[2], self.plate[3]);
        let c = ctx.voltage_color(self.base.volts[1], hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(
            self.currentg * (self.base.volts[1] - self.base.volts[2]),
            hl,
        ) {
            d.set_color(&c);
        }
        for i in (0..8).step_by(2) {
            draw_thick_line(d, self.grid[i], self.grid[i + 1]);
        }
        let c = ctx.voltage_color(self.base.volts[2], hl);
        d.set_color(&c);
        for i in 0..3 {
            draw_thick_line(d, self.cath[i], self.cath[i + 1]);
        }

        let (cp, cc, cg) = (self.currentp, self.currentc, self.currentg);
        self.curcountp = crate::elm::dot_count_add(cp, self.curcountp, ctx.s);
        self.curcountc = crate::elm::dot_count_add(cc, self.curcountc, ctx.s);
        self.curcountg = crate::elm::dot_count_add(cg, self.curcountg, ctx.s);
        if !ctx.is_dragging() {
            let (a, b, c2) = (self.curcountp, self.curcountc, self.curcountg);
            self.draw_dots_range(d, ctx, self.plate[0], self.midgrid, a);
            self.draw_dots_range(d, ctx, self.midgrid, self.midcath, b);
            self.draw_dots_range(d, ctx, self.midcath, self.cath[1], b + 8.0);
            self.draw_dots_range(d, ctx, self.cath[1], self.cath[0], b + 8.0);
            self.draw_dots_range(d, ctx, self.base.point1, self.midgrid, c2);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("mu", self.mu).with_dimensionless(true)),
            1 => Some(crate::elm::EditInfo::text("kg1", self.kg1).with_dimensionless(true)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 && ei.value > 0.0 {
            self.mu = ei.value;
        }
        if n == 1 && ei.value > 0.0 {
            self.kg1 = ei.value;
        }
    }
}

// ===========================================================================
// Thermistor / photoresistor
// ===========================================================================

/// `ThermistorNTCElm` — an NTC thermistor whose resistance follows the
/// two-point B-parameter equation.
///
/// The original drove `position` from a GUI slider (`slider.getValue()`).
/// There is no slider here, so the element keeps the equivalent integer
/// position itself; `set_points` derives `position` from it exactly as the
/// original derived it from the widget, which keeps the model's behaviour
/// (including its quantisation) intact.
pub struct ThermistorNTCElm {
    pub base: crate::elm::Base,
    /// Slider position, 0.005..0.995.
    pub position: f64,
    pub resistance: f64,
    pub min_tempr: f64,
    pub max_tempr: f64,
    pub temperature: f64,
    pub r25: f64,
    pub r50: f64,
    /// Maximum resistance, reached at the slider's minimum temperature.
    pub rneg40: f64,
    pub b25100: f64,
    pub slider_text: String,
    /// The slider's integer value, which the GUI would have supplied.
    pub slider_value: i32,
}

impl ThermistorNTCElm {
    /// `t0` — 0 °C in kelvin.
    pub const T0: f64 = 273.15;

    pub fn new(x: i32, y: i32) -> Self {
        let mut e = ThermistorNTCElm {
            base: crate::elm::Base::at(x, y),
            position: 0.34,
            resistance: 0.0,
            min_tempr: -40.0,
            max_tempr: 150.0,
            temperature: 0.0,
            r25: 10000.0,
            r50: 3605.0,
            rneg40: 0.0,
            b25100: 0.0,
            slider_text: "Temperature".to_string(),
            slider_value: 34,
        };
        e.rneg40 = e.calc_resistance(e.min_tempr);
        e.b25100 = e.calc_b25100();
        e.temperature = e.tempr_from_slider_pos();
        e.resistance = e.calc_resistance(e.temperature);
        e
    }

    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
    ) -> Self {
        let mut e = ThermistorNTCElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.r25 = toks.next_f64().unwrap_or(10000.0);
        e.r50 = toks.next_f64().unwrap_or(3605.0);
        e.min_tempr = toks.next_f64().unwrap_or(-40.0);
        e.max_tempr = toks.next_f64().unwrap_or(150.0);
        e.position = toks.next_f64().unwrap_or(0.34);
        e.slider_value = (e.position * 100.0) as i32;
        e.b25100 = e.calc_b25100();
        e.temperature = e.tempr_from_slider_pos();
        e.resistance = e.calc_resistance(e.temperature);
        e.rneg40 = e.calc_resistance(e.min_tempr);
        e.slider_text = toks
            .next()
            .map(|t| crate::models::unescape(&t))
            .unwrap_or_default();
        e
    }

    /// `ThermistorNTCElm.calcResistance`.
    pub fn calc_resistance(&self, tempr: f64) -> f64 {
        let t25 = Self::T0 + 25.0;
        (self.r25 * (self.b25100 * ((1.0 / (tempr + Self::T0)) - (1.0 / t25))).exp() + 0.5)
            .floor()
    }

    /// `ThermistorNTCElm.temprFromSliderPos`.
    pub fn tempr_from_slider_pos(&self) -> f64 {
        (self.position * (self.max_tempr - self.min_tempr) + self.min_tempr + 0.5).floor()
    }

    /// `ThermistorNTCElm.calcB25100`.
    pub fn calc_b25100(&self) -> f64 {
        let kelvin1 = Self::T0 + 25.0;
        let kelvin2 = Self::T0 + 50.0;
        if self.r25 <= 0.0 || self.r50 <= 0.0 {
            return 0.0;
        }
        (self.r25.ln() - self.r50.ln()) / ((1.0 / kelvin1) - (1.0 / kelvin2))
    }

    fn refresh(&mut self) {
        self.rneg40 = self.calc_resistance(self.min_tempr);
        self.b25100 = self.calc_b25100();
        self.temperature = self.tempr_from_slider_pos();
        self.resistance = self.calc_resistance(self.temperature);
    }
}

// `rneg40` is stored and reported by the original; the model itself only uses
// `b25100` and `r25`/`r50`.
impl Elm for ThermistorNTCElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::ThermistorNtc
    }
    fn dump_type(&self) -> i32 {
        350
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {} {} {}",
            self.dump_base(),
            self.r25,
            self.r50,
            self.min_tempr,
            self.max_tempr,
            self.position,
            crate::models::escape(&self.slider_text)
        )
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(32);
        // The GUI slider's value is what the original read back here.
        self.position = self.slider_value as f64 * 0.0099 + 0.005;
        self.temperature = self.tempr_from_slider_pos();
        self.resistance = self.calc_resistance(self.temperature);
    }

    fn stamp(&mut self, st: &mut State) {
        self.temperature = self.tempr_from_slider_pos();
        self.resistance = self.calc_resistance(self.temperature);
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_resistor(n0, n1, self.resistance);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        self.base.current = (self.base.volts[0] - self.base.volts[1]) / self.resistance;
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "thermistor".to_string();
        arr[1] = format!("I = {}", units::get_current_dtext(self.get_current()));
        arr[2] = format!("Vd = {}", units::get_voltage_dtext(self.get_voltage_diff()));
        arr[3] = format!(
            "R = {}",
            units::get_unit_text(self.resistance, units::OHM_STRING)
        );
        arr[4] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
        arr[5] = format!("T = {}", units::get_unit_text(self.temperature, "°C"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.draw_variable_resistor(d, ctx, 6);
        if ctx.s.show_values {
            self.temperature = self.tempr_from_slider_pos();
            self.resistance = self.calc_resistance(self.temperature);
            let s = format!(
                "{}°C={}{}",
                self.temperature,
                units::get_short_unit_text(self.resistance, ""),
                units::OHM_STRING
            );
            self.draw_values(d, ctx, &s, 6.0);
        }
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("R at 25°C", self.r25)),
            1 => Some(crate::elm::EditInfo::text("R at 50°C", self.r50)),
            2 => Some(crate::elm::EditInfo::text(
                "Slider min temp (°C)",
                self.min_tempr,
            )),
            3 => Some(crate::elm::EditInfo::text(
                "Slider max temp (°C)",
                self.max_tempr,
            )),
            4 => {
                let mut ei = crate::elm::EditInfo::text("Slider Text", 0.0);
                ei.text = Some(self.slider_text.clone());
                Some(ei)
            }
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 => self.r25 = ei.value,
            1 => self.r50 = ei.value,
            2 => self.min_tempr = ei.value,
            3 => self.max_tempr = ei.value,
            4 => {
                if let Some(t) = ei.text_value() {
                    self.slider_text = t;
                }
            }
            _ => {}
        }
        self.refresh();
    }
}

/// `LDRElm` — a light-dependent resistor.
///
/// The model is the original's straight line in the lux/resistance plane:
/// `R = (maxLux - lux + 1) * 10`, so resistance falls as the slider (light
/// level) rises.
pub struct LDRElm {
    pub base: crate::elm::Base,
    pub position: f64,
    pub resistance: f64,
    pub min_lux: f64,
    pub max_lux: f64,
    pub lux: f64,
    pub slider_text: String,
    pub slider_value: i32,
}

impl LDRElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = LDRElm {
            base: crate::elm::Base::at(x, y),
            position: 0.34,
            resistance: 0.0,
            min_lux: 0.1,
            max_lux: 10000.0,
            lux: 0.0,
            slider_text: "Light Brightness".to_string(),
            slider_value: 34,
        };
        e.lux = e.lux_from_slider_pos();
        e.resistance = e.calc_resistance(e.lux);
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = LDRElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.position = toks.next_f64().unwrap_or(0.34);
        e.slider_value = (e.position * 100.0) as i32;
        e.lux = e.lux_from_slider_pos();
        e.resistance = e.calc_resistance(e.lux);
        e.slider_text = toks
            .next()
            .map(|t| crate::models::unescape(&t))
            .unwrap_or_default();
        e
    }

    /// `LDRElm.calcResistance`.
    pub fn calc_resistance(&self, lux: f64) -> f64 {
        ((self.max_lux - lux + 1.0) * 10.0 + 0.5).floor()
    }

    /// `LDRElm.LuxFromSliderPos`.
    pub fn lux_from_slider_pos(&self) -> f64 {
        self.max_lux * self.position + self.min_lux
    }
}

impl Elm for LDRElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Ldr
    }
    fn dump_type(&self) -> i32 {
        374
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.dump_base(),
            self.position,
            crate::models::escape(&self.slider_text)
        )
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(32);
        self.position = self.slider_value as f64 * 0.0099 + 0.0001;
        self.lux = self.lux_from_slider_pos();
        self.resistance = self.calc_resistance(self.lux);
    }

    fn stamp(&mut self, st: &mut State) {
        self.lux = self.lux_from_slider_pos();
        self.resistance = self.calc_resistance(self.lux);
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_resistor(n0, n1, self.resistance);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        self.base.current = (self.base.volts[0] - self.base.volts[1]) / self.resistance;
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "photoresistor".to_string();
        arr[1] = format!("I = {}", units::get_current_dtext(self.get_current()));
        arr[2] = format!("Vd = {}", units::get_voltage_dtext(self.get_voltage_diff()));
        arr[3] = format!(
            "R = {}",
            units::get_unit_text(self.resistance, units::OHM_STRING)
        );
        arr[4] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.draw_variable_resistor(d, ctx, 6);
        if ctx.s.show_values {
            self.lux = self.lux_from_slider_pos();
            self.resistance = self.calc_resistance(self.lux);
            let s = format!(
                "{}{}",
                units::get_short_unit_text(self.resistance, ""),
                units::OHM_STRING
            );
            self.draw_values(d, ctx, &s, 6.0);
        }
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n != 0 {
            return None;
        }
        let mut ei = crate::elm::EditInfo::text("Slider Text", 0.0);
        ei.text = Some(self.slider_text.clone());
        Some(ei)
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            if let Some(t) = ei.text_value() {
                self.slider_text = t;
            }
        }
        self.lux = self.lux_from_slider_pos();
        self.resistance = self.calc_resistance(self.lux);
    }
}

/// The zig-zag body shared by the thermistor and the photoresistor.
///
/// The original drew both inside a canvas transform so the symbol rotates with
/// the element; the same transform is used here, which is why the coordinates
/// below are local to `lead1`.
trait VariableResistorDraw {
    fn draw_variable_resistor(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx, hs: i32);
}

/// Set up the `lead1`-local transform and return the body length, or `None`
/// when the element is degenerate.
fn begin_variable_resistor(
    lead1: Point,
    lead2: Point,
    d: &mut DisplayList,
) -> Option<f64> {
    let len = crate::geom::distance(lead1, lead2);
    if len == 0.0 {
        return None;
    }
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
    Some(len)
}

fn end_variable_resistor(d: &mut DisplayList) {
    d.set_line_width(1.0);
    d.restore();
}

/// The resistor body itself, in local coordinates.
fn draw_resistor_body(d: &mut DisplayList, len: f64, hs: i32, euro: bool) {
    let hsf = hs as f64;
    if !euro {
        d.set_line_width(3.0);
        let mut prev = 0.0f64;
        for i in 0..4 {
            let a = (1.0 + 4.0 * i as f64) * len / 16.0;
            let b = (3.0 + 4.0 * i as f64) * len / 16.0;
            d.draw_line(prev as i32, 0, a as i32, hsf as i32);
            d.draw_line(a as i32, hsf as i32, b as i32, -hsf as i32);
            prev = b;
        }
        d.draw_line(prev as i32, -hsf as i32, len as i32, 0);
        d.set_line_width(1.0);
    } else {
        d.draw_rect(0, -hs, len as i32, hs * 2);
    }
}

impl VariableResistorDraw for ThermistorNTCElm {
    fn draw_variable_resistor(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx, hs: i32) {
        let (point1, point2) = (self.base.point1, self.base.point2);
        let (lead1, lead2) = (self.base.lead1, self.base.lead2);
        self.set_bbox_pts(point1, point2, hs as f64);
        let (v1, v2) = (self.base.volts[0], self.base.volts[1]);
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color((v1 + v2) / 2.0, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let Some(len) = begin_variable_resistor(lead1, lead2, d) else {
            return;
        };
        draw_resistor_body(d, len, hs, ctx.s.euro_resistors);
        // The thermistor slash: 0 is the middle of the resistor body.
        let hsf = hs as f64;
        d.draw_line(-hs, (hsf * 2.0) as i32, hs, (hsf * 2.0) as i32);
        d.draw_line(hs, (hsf * 2.0) as i32, len as i32, (-hsf * 2.0) as i32);
        end_variable_resistor(d);
    }
}

impl VariableResistorDraw for LDRElm {
    fn draw_variable_resistor(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx, hs: i32) {
        let (point1, point2) = (self.base.point1, self.base.point2);
        let (lead1, lead2) = (self.base.lead1, self.base.lead2);
        self.set_bbox_pts(point1, point2, hs as f64);
        let (v1, v2) = (self.base.volts[0], self.base.volts[1]);
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color((v1 + v2) / 2.0, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let Some(len) = begin_variable_resistor(lead1, lead2, d) else {
            return;
        };
        draw_resistor_body(d, len, hs, ctx.s.euro_resistors);
        // Two incoming-light arrows, in local coordinates.
        d.draw_line(-8, 26, 8, 12);
        d.draw_line(2, 12, 8, 12);
        d.draw_line(8, 12, 8, 18);
        d.draw_line(12, 26, 26, 12);
        d.draw_line(20, 12, 26, 12);
        d.draw_line(26, 12, 26, 18);
        end_variable_resistor(d);
    }
}

// ===========================================================================
// Lamp
// ===========================================================================

/// `LampElm` — an incandescent bulb.
///
/// The filament resistance is a function of temperature, from the Intusoft
/// non-linear model
/// `nom_r*(1.26104 - 4.90662*sqrt(17.1839/T - 0.00318794) - 7.8569/(T-187.56))`,
/// and the temperature follows the dissipated power with separate warm-up and
/// cool-down time constants. That is what makes the cold inrush current exceed
/// the steady-state current.
pub struct LampElm {
    pub base: crate::elm::Base,
    pub resistance: f64,
    /// Filament temperature in kelvin.
    pub temp: f64,
    pub nom_pow: f64,
    pub nom_v: f64,
    pub warm_time: f64,
    pub cool_time: f64,
    pub bulb_lead: [Point; 2],
    pub filament: [Point; 2],
    pub bulb: Point,
    pub bulb_r: i32,
}

/// `LampElm.roomTemp`.
pub const LAMP_ROOM_TEMP: f64 = 300.0;
const LAMP_FILAMENT_LEN: f64 = 24.0;

impl LampElm {
    pub fn new(x: i32, y: i32) -> Self {
        LampElm {
            base: crate::elm::Base::at(x, y),
            resistance: 100.0,
            temp: LAMP_ROOM_TEMP,
            nom_pow: 100.0,
            nom_v: 120.0,
            warm_time: 0.4,
            cool_time: 0.4,
            bulb_lead: [Point::new(0, 0); 2],
            filament: [Point::new(0, 0); 2],
            bulb: Point::new(0, 0),
            bulb_r: 20,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = LampElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        let mut temp = toks.next_f64().unwrap_or(LAMP_ROOM_TEMP);
        if temp.is_nan() {
            temp = LAMP_ROOM_TEMP;
        }
        e.temp = temp;
        e.nom_pow = toks.next_f64().unwrap_or(100.0);
        e.nom_v = toks.next_f64().unwrap_or(120.0);
        e.warm_time = toks.next_f64().unwrap_or(0.4);
        e.cool_time = toks.next_f64().unwrap_or(0.4);
        e
    }

    /// `LampElm.getTempColor`.
    pub fn temp_color(&self) -> crate::color::Color {
        let t = self.temp;
        if t < 1200.0 {
            let x = (255.0 * (t - 800.0) / 400.0) as i32;
            return crate::color::Color::rgb(x.max(0), 0, 0);
        }
        if t < 1700.0 {
            let x = (255.0 * (t - 1200.0) / 500.0) as i32;
            return crate::color::Color::rgb(255, x.max(0), 0);
        }
        if t < 2400.0 {
            let x = (255.0 * (t - 1700.0) / 700.0) as i32;
            return crate::color::Color::rgb(255, 255, x.max(0));
        }
        crate::color::Color::WHITE
    }
}

impl Elm for LampElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Lamp
    }
    fn dump_type(&self) -> i32 {
        181
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {} {}",
            self.dump_base(),
            self.temp,
            self.nom_pow,
            self.nom_v,
            self.warm_time,
            self.cool_time
        )
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        self.base_set_points();
        let llen = 16;
        self.calc_leads(llen);
        let (lead1, lead2) = (self.base.lead1, self.base.lead2);
        self.bulb_r = 20;
        self.filament[0] =
            crate::geom::interp_point_offset(lead1, lead2, 0.0, LAMP_FILAMENT_LEN);
        self.filament[1] =
            crate::geom::interp_point_offset(lead1, lead2, 1.0, LAMP_FILAMENT_LEN);
        let br = LAMP_FILAMENT_LEN - ((self.bulb_r * self.bulb_r - llen * llen) as f64).sqrt();
        self.bulb_lead[0] = crate::geom::interp_point_offset(lead1, lead2, 0.0, br);
        self.bulb_lead[1] = crate::geom::interp_point_offset(lead1, lead2, 1.0, br);
        self.bulb = interp_point(self.filament[0], self.filament[1], 0.5);
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_non_linear(n0);
        st.stamp_non_linear(n1);
    }

    fn start_iteration(&mut self, st: &mut State) {
        let nom_r = self.nom_v * self.nom_v / self.nom_pow;
        let tp = if self.temp > 5390.0 { 5390.0 } else { self.temp };
        self.resistance = nom_r
            * (1.26104 - 4.90662 * (17.1839 / tp - 0.00318794).sqrt() - 7.8569 / (tp - 187.56));
        let cap = 1.57e-4 * self.nom_pow;
        let capw = cap * self.warm_time / 0.4;
        let capc = cap * self.cool_time / 0.4;
        self.temp += self.get_power() * st.time_step / capw;
        let cr = 2600.0 / self.nom_pow;
        self.temp -= st.time_step * (self.temp - LAMP_ROOM_TEMP) / (capc * cr);
    }

    fn do_step(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_resistor(n0, n1, self.resistance);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        self.base.current = (self.base.volts[0] - self.base.volts[1]) / self.resistance;
        if self.resistance == 0.0 {
            self.base.current = 0.0;
        }
    }

    fn reset(&mut self) {
        for v in self.base.volts.iter_mut() {
            *v = 0.0;
        }
        self.temp = LAMP_ROOM_TEMP;
        // Not zero: `startIteration` runs after the first stamp, so the
        // resistance must be usable (and non-zero) before then.
        self.resistance = 100.0;
        self.base.curcount = 0.0;
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "lamp".to_string();
        crate::elm::basic_info(self, arr);
        arr[3] = format!(
            "R = {}",
            units::get_unit_text(self.resistance, units::OHM_STRING)
        );
        arr[4] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
        arr[5] = format!("T = {} K", self.temp as i32);
    }

    fn can_view_in_scope(&self) -> bool {
        true
    }

    fn can_show_value_in_scope(&self, v: i32) -> bool {
        v == VAL_R
    }

    fn get_scope_value(&self, x: i32) -> f64 {
        if x == VAL_R {
            self.resistance
        } else {
            match x {
                crate::scope::VAL_CURRENT => self.get_current(),
                crate::scope::VAL_POWER => self.get_power(),
                _ => self.get_voltage_diff(),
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

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (v1, v2) = (self.base.volts[0], self.base.volts[1]);
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox_pts(point1, point2, 4.0);
        let (bx, by, br) = (self.bulb.x, self.bulb.y, self.bulb_r);
        self.adjust_bbox(bx - br, by - br, bx + br, by + br);
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        } else {
            let c = self.temp_color();
            d.set_color(&c);
        }
        d.fill_oval(bx - br, by - br, br * 2, br * 2);
        d.set_color(&crate::color::Color::WHITE);
        draw_thick_circle(d, bx as f64, by as f64, br as f64);
        let (lead1, lead2) = (self.base.lead1, self.base.lead2);
        let c = ctx.voltage_color(v1, hl);
        d.set_color(&c);
        draw_thick_line(d, lead1, self.filament[0]);
        let c = ctx.voltage_color(v2, hl);
        d.set_color(&c);
        draw_thick_line(d, lead2, self.filament[1]);
        let c = ctx.voltage_color((v1 + v2) * 0.5, hl);
        d.set_color(&c);
        draw_thick_line(d, self.filament[0], self.filament[1]);

        let cc = self.update_dot_count(ctx);
        if !ctx.is_dragging() {
            let mid = (self.base.dn - 16.0) / 2.0;
            self.draw_dots_range(d, ctx, point1, lead1, cc);
            self.draw_dots_range(d, ctx, lead1, self.filament[0], cc + mid);
            self.draw_dots_range(d, ctx, self.filament[0], self.filament[1], cc + mid + LAMP_FILAMENT_LEN);
            self.draw_dots_range(
                d,
                ctx,
                self.filament[1],
                lead2,
                cc + mid + LAMP_FILAMENT_LEN + 16.0,
            );
            self.draw_dots_range(d, ctx, lead2, point2, cc);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("Nominal Power", self.nom_pow)),
            1 => Some(crate::elm::EditInfo::text("Nominal Voltage", self.nom_v)),
            2 => Some(crate::elm::EditInfo::text("Warmup Time (s)", self.warm_time)),
            3 => Some(crate::elm::EditInfo::text("Cooldown Time (s)", self.cool_time)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if ei.value <= 0.0 {
            return;
        }
        match n {
            0 => self.nom_pow = ei.value,
            1 => self.nom_v = ei.value,
            2 => self.warm_time = ei.value,
            3 => self.cool_time = ei.value,
            _ => {}
        }
    }
}

// ===========================================================================
// Analog output
// ===========================================================================

/// `OutputElm.FLAG_VALUE`.
const OUTPUT_FLAG_VALUE: i32 = 1;

/// `OutputElm` — a labelled post that can display its voltage.
pub struct OutputElm {
    pub base: crate::elm::Base,
    pub scale: i32,
}

impl OutputElm {
    pub fn new(x: i32, y: i32) -> Self {
        OutputElm {
            base: crate::elm::Base::at(x, y),
            scale: crate::elm::measure::SCALE_AUTO,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        OutputElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            scale: toks.next_i32().unwrap_or(crate::elm::measure::SCALE_AUTO),
        }
    }

    pub fn show_value(&self) -> bool {
        self.base.flags & OUTPUT_FLAG_VALUE != 0
    }
}

impl Elm for OutputElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Output
    }
    fn dump_type(&self) -> i32 {
        'O' as i32
    }

    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.scale)
    }

    fn post_count(&self) -> usize {
        1
    }

    fn set_points(&mut self) {
        self.base_set_points();
        if self.base.dn != 0.0 {
            self.base.lead1 = interp_point(
                self.base.point1,
                self.base.point2,
                1.0 - 20.0 / self.base.dn,
            );
        } else {
            self.base.lead1 = Point::new(0, 0);
        }
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "output".to_string();
        arr[1] = format!("V = {}", units::get_voltage_text(self.base.volts[0]));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2) = (self.base.point1, self.base.point2);
        let hl = self.needs_highlight(ctx);
        d.set_font(14.0, hl);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.white_color.clone()
        };
        d.set_color(&col);
        let s = if self.show_value() {
            units::get_unit_text_with_scale(self.base.volts[0], "V", self.scale)
        } else {
            "out".to_string()
        };
        if self.base.dn != 0.0 {
            let w = ctx.measure(&s, 14.0, hl);
            self.base.lead1 = interp_point(point1, point2, 1.0 - (w / 2.0 + 8.0) / self.base.dn);
        }
        let lead1 = self.base.lead1;
        self.set_bbox(point1.x, point1.y, lead1.x, lead1.y);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string(&s, self.base.x2, self.base.y2);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        if hl {
            d.set_color(&ctx.s.select_color.clone());
        }
        draw_thick_line(d, point1, lead1);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::checkbox(
                "Show Voltage",
                0.0,
                self.show_value(),
            )),
            1 => Some(crate::elm::EditInfo::choice(
                "Scale",
                vec![
                    "Auto".to_string(),
                    "V".to_string(),
                    "mV".to_string(),
                    "uV".to_string(),
                ],
                self.scale,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            if ei.checked() {
                self.base.flags |= OUTPUT_FLAG_VALUE;
            } else {
                self.base.flags &= !OUTPUT_FLAG_VALUE;
            }
        }
        if n == 1 {
            self.scale = ei.selected();
        }
    }
}

// ===========================================================================
// Audio
// ===========================================================================

/// `AudioOutputElm` — records the node voltage into a sample buffer, one
/// averaged sample per `sampleStep`, so the buffer can be played back.
///
/// Producing sound is the GUI's job: this element only owns the recording.
/// [`AudioOutputElm::play_samples`] returns the same integer sample stream the
/// original's `play()` handed to the Web Audio API, and
/// [`AudioOutputElm::needs_device`] says whether there is one to hand it to
/// (always false in the core).
pub struct AudioOutputElm {
    pub base: crate::elm::Base,
    pub data_count: usize,
    pub data_ptr: usize,
    pub data: Vec<f64>,
    pub data_full: bool,
    pub sampling_rate: i32,
    pub label_num: i32,
    pub duration: f64,
    pub sample_step: f64,
    pub data_start: f64,
    pub data_sample_count: i32,
    pub next_data_sample: f64,
    pub data_sample: f64,
}

/// `AudioOutputElm.lastSamplingRate` — the value a new element gets.
pub const AUDIO_DEFAULT_SAMPLING_RATE: i32 = 8000;

impl AudioOutputElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = AudioOutputElm {
            base: crate::elm::Base::at(x, y),
            data_count: 0,
            data_ptr: 0,
            data: Vec::new(),
            data_full: false,
            sampling_rate: AUDIO_DEFAULT_SAMPLING_RATE,
            label_num: 1,
            duration: 1.0,
            sample_step: 0.0,
            data_start: 0.0,
            data_sample_count: 0,
            next_data_sample: 0.0,
            data_sample: 0.0,
        };
        e.set_data_count();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = AudioOutputElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.duration = toks.next_f64().unwrap_or(1.0);
        e.sampling_rate = toks.next_i32().unwrap_or(AUDIO_DEFAULT_SAMPLING_RATE);
        e.label_num = toks.next_i32().unwrap_or(1);
        e.set_data_count();
        e
    }

    /// `AudioOutputElm.setDataCount`.
    pub fn set_data_count(&mut self) {
        let n = (self.sampling_rate as f64 * self.duration) as usize;
        self.data_count = n.max(1);
        self.data = vec![0.0; self.data_count];
        self.data_start = 0.0;
        self.data_ptr = 0;
        self.data_full = false;
        self.sample_step = 1.0 / self.sampling_rate as f64;
        self.next_data_sample = self.sample_step;
    }

    /// Number of samples currently held.
    pub fn sample_count(&self) -> usize {
        if self.data_full {
            self.data_count
        } else {
            self.data_ptr
        }
    }

    pub fn has_data(&self) -> bool {
        self.data_full || self.data_ptr > 0
    }

    /// The core has no audio device; a front end must supply one.
    pub fn needs_device(&self) -> bool {
        true
    }

    /// The timestep the original asked the user to switch to.
    pub fn target_time_step(&self) -> f64 {
        self.sample_step / 8.0
    }

    /// `AudioOutputElm.play` without the device: rescales the recorded samples
    /// to signed 16-bit, with the original's fade-in/fade-out, and returns them
    /// with the sampling rate to play them at. `None` when there is not yet
    /// enough data.
    pub fn play_samples(&self) -> Option<(Vec<i32>, i32)> {
        let mut ct = self.data_ptr;
        let mut base = 0usize;
        if self.data_full {
            ct = self.data_count;
            base = self.data_ptr;
        }
        if (ct as f64) * self.sample_step < 0.05 {
            return None;
        }
        // The original scanned `data[i]`, not the rotated buffer; that is kept
        // so the gain matches.
        let mut max = -1e8f64;
        let mut min = 1e8f64;
        for i in 0..ct {
            if self.data[i] > max {
                max = self.data[i];
            }
            if self.data[i] < min {
                min = self.data[i];
            }
        }
        let adj = -(max + min) / 2.0;
        let mult = (0.25 * 32766.0) / (max + adj);
        let fade_len = self.sampling_rate / 20;
        let fade_out = ct as i32 - fade_len;
        let fade_mult = mult / fade_len.max(1) as f64;
        let mut arr = Vec::with_capacity(ct);
        for i in 0..ct {
            let fade = if (i as i32) < fade_len {
                i as f64 * fade_mult
            } else if (i as i32) > fade_out {
                (ct - i) as f64 * fade_mult
            } else {
                mult
            };
            let s = ((self.data[(i + base) % self.data_count] + adj) * fade) as i32;
            arr.push(s);
        }
        Some((arr, self.sampling_rate))
    }
}

impl Elm for AudioOutputElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::AudioOutput
    }
    fn dump_type(&self) -> i32 {
        211
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {}",
            self.dump_base(),
            self.duration,
            self.sampling_rate,
            self.label_num
        )
    }

    fn post_count(&self) -> usize {
        1
    }

    fn reset(&mut self) {
        self.data_ptr = 0;
        self.data_full = false;
        self.data_sample_count = 0;
        self.next_data_sample = 0.0;
        self.data_sample = 0.0;
    }

    fn set_points(&mut self) {
        self.base_set_points();
        if self.base.dn != 0.0 {
            self.base.lead1 = interp_point(
                self.base.point1,
                self.base.point2,
                1.0 - 40.0 / self.base.dn,
            );
        } else {
            self.base.lead1 = Point::new(0, 0);
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        self.data_sample += self.base.volts[0];
        self.data_sample_count += 1;
        if st.t >= self.next_data_sample {
            self.next_data_sample += self.sample_step;
            if self.data_ptr < self.data_count {
                self.data[self.data_ptr] = self.data_sample / self.data_sample_count as f64;
                self.data_ptr += 1;
            }
            self.data_sample_count = 0;
            self.data_sample = 0.0;
            if self.data_ptr >= self.data_count {
                self.data_ptr = 0;
                self.data_full = true;
            }
        }
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "audio output".to_string();
        arr[1] = format!("V = {}", units::get_voltage_text(self.base.volts[0]));
        let ct = self.sample_count();
        let dur = self.sample_step * ct as f64;
        arr[2] = format!(
            "start = {}",
            units::get_unit_text(self.data_start, "s")
        );
        arr[3] = format!("dur = {}", units::get_unit_text(dur, "s"));
        arr[4] = if self.data_full {
            format!("samples = {ct}")
        } else {
            format!("samples = {ct}/{}", self.data_count)
        };
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2) = (self.base.point1, self.base.point2);
        let hl = self.needs_highlight(ctx);
        let s = if self.label_num > 1 {
            format!("Audio {}", self.label_num)
        } else {
            "Audio Out".to_string()
        };
        d.set_font(14.0, hl);
        let w = ctx.measure(&s, 14.0, hl);
        // The progress bar behind the label.
        let pct = if self.data_full {
            w
        } else if self.data_count > 0 {
            w * self.data_ptr as f64 / self.data_count as f64
        } else {
            0.0
        };
        d.set_color(&crate::color::Color::DARK_GRAY);
        d.fill_rect(
            self.base.x2 - (w / 2.0) as i32,
            self.base.y2 - 10,
            pct as i32,
            20,
        );
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.white_color.clone()
        };
        d.set_color(&col);
        if self.base.dn != 0.0 {
            self.base.lead1 = interp_point(point1, point2, 1.0 - (w / 2.0 + 8.0) / self.base.dn);
        }
        let lead1 = self.base.lead1;
        self.set_bbox(point1.x, point1.y, lead1.x, lead1.y);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string(&s, self.base.x2, self.base.y2);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("Duration (s)", self.duration)),
            1 => Some(crate::elm::EditInfo::choice(
                "Sampling Rate",
                AUDIO_SAMPLING_RATES.iter().map(|r| r.to_string()).collect(),
                AUDIO_SAMPLING_RATES
                    .iter()
                    .position(|r| *r == self.sampling_rate)
                    .unwrap_or(0) as i32,
            )),
            // The original put a play button here; a core has no device.
            2 => Some(crate::elm::EditInfo::button(
                "Play",
                if self.has_data() {
                    "Play Audio"
                } else {
                    "No Audio Yet"
                },
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 && ei.value > 0.0 {
            self.duration = ei.value;
            self.set_data_count();
        }
        if n == 1 {
            let idx = ei.selected();
            if let Some(&nsr) = AUDIO_SAMPLING_RATES.get(idx.max(0) as usize) {
                if nsr != self.sampling_rate {
                    self.sampling_rate = nsr;
                    self.set_data_count();
                }
            }
        }
    }
}

/// `AudioOutputElm.samplingRateChoices`.
pub const AUDIO_SAMPLING_RATES: [i32; 5] = [8000, 11025, 16000, 22050, 44100];

/// `AudioInputElm` — a rail driven by a recorded audio sample buffer.
///
/// Loading a file is the GUI's job; [`AudioInputElm::set_data`] accepts the
/// decoded samples and [`AudioInputElm::needs_device`] reports whether the
/// element is still waiting for one. With no data the rail simply sits at 0 V,
/// as the original's `getVoltage()` did when `data` was null. The file number
/// is dumped (not the samples) so that cut/paste keeps the association, exactly
/// as in the original.
pub struct AudioInputElm {
    pub r: RailElm,
    pub data: Option<Vec<f64>>,
    pub time_offset: f64,
    pub sampling_rate: i32,
    pub file_num: i32,
    pub file_name: Option<String>,
    pub max_voltage: f64,
    pub start_position: f64,
}

impl AudioInputElm {
    pub fn new(x: i32, y: i32) -> Self {
        AudioInputElm {
            r: RailElm::new(x, y, WF_AC),
            data: None,
            time_offset: 0.0,
            sampling_rate: 0,
            file_num: 0,
            file_name: None,
            max_voltage: 5.0,
            start_position: 0.0,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = AudioInputElm {
            r: RailElm::undump(x1, y1, x2, y2, f, toks),
            data: None,
            time_offset: 0.0,
            sampling_rate: 0,
            file_num: 0,
            file_name: None,
            max_voltage: 5.0,
            start_position: 0.0,
        };
        e.r.v.waveform = WF_AC;
        e.max_voltage = toks.next_f64().unwrap_or(5.0);
        e.start_position = toks.next_f64().unwrap_or(0.0);
        e.file_num = toks.next_i32().unwrap_or(0);
        e
    }

    /// The decoded samples for a file. A GUI calls this after decoding the
    /// file the user picked; the number identifies the file across a
    /// save/cut/paste round trip.
    pub fn set_data(
        &mut self,
        file_name: Option<String>,
        samples: Vec<f64>,
        sampling_rate: i32,
        file_num: i32,
    ) {
        self.file_name = file_name;
        self.data = Some(samples);
        self.sampling_rate = sampling_rate;
        self.file_num = file_num;
    }

    /// The core has no audio file decoder; a front end must supply one.
    pub fn needs_device(&self) -> bool {
        self.data.is_none()
    }

    /// `AudioInputElm.getVoltage`.
    pub fn get_voltage(&mut self) -> f64 {
        let data = match &self.data {
            Some(d) => d,
            None => return 0.0,
        };
        if self.time_offset < self.start_position {
            self.time_offset = self.start_position;
        }
        let mut ptr = (self.time_offset * self.sampling_rate as f64) as i64;
        if self.sampling_rate <= 0 || ptr >= data.len() as i64 {
            ptr = 0;
            self.time_offset = 0.0;
        }
        data[ptr.max(0) as usize] * self.max_voltage
    }

    pub fn rail_text(&self) -> String {
        match &self.file_name {
            Some(n) => n.clone(),
            None => "No file".to_string(),
        }
    }
}

impl Elm for AudioInputElm {
    fn base(&self) -> &crate::elm::Base {
        &self.r.v.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.r.v.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::AudioInput
    }
    fn dump_type(&self) -> i32 {
        411
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {}",
            self.r.v.dump_with_type(411),
            self.max_voltage,
            self.start_position,
            self.file_num
        )
    }

    fn post_count(&self) -> usize {
        1
    }

    fn has_ground_connection(&self, _n1: usize) -> bool {
        true
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn set_points(&mut self) {
        self.r.set_points();
    }

    fn stamp(&mut self, st: &mut State) {
        let n0 = self.r.v.base.nodes[0];
        let vs = self.r.v.base.volt_source as usize;
        st.stamp_voltage_source_dynamic(0, n0, vs);
    }

    fn do_step(&mut self, st: &mut State) {
        let v = self.get_voltage();
        let n0 = self.r.v.base.nodes[0];
        let vs = self.r.v.base.volt_source as usize;
        st.update_voltage_source(0, n0, vs, v);
    }

    fn reset(&mut self) {
        // The original overrode `RailElm.reset` outright, so only the playback
        // position is rewound.
        self.time_offset = self.start_position;
    }

    fn step_finished(&mut self, st: &mut State) {
        self.time_offset += st.time_step;
    }

    fn get_voltage_diff(&self) -> f64 {
        self.r.v.base.volts[0]
    }

    fn get_power(&self) -> f64 {
        -self.get_voltage_diff() * self.r.v.base.current
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "audio input".to_string();
        if self.data.is_none() {
            arr[1] = "no file loaded".to_string();
            return;
        }
        arr[1] = format!("V = {}", units::get_voltage_text(self.r.v.base.volts[0]));
        arr[2] = format!("pos = {}", units::get_unit_text(self.time_offset, "s"));
        let dur = self.data.as_ref().map(|d| d.len()).unwrap_or(0) as f64
            / self.sampling_rate.max(1) as f64;
        arr[3] = format!("dur = {}", units::get_unit_text(dur, "s"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2) = (self.r.v.base.point1, self.r.v.base.point2);
        let dn = self.r.v.base.dn;
        let (size, bold) = ctx.s.units_font;
        let text = self.rail_text();
        let mut w = ctx.measure(&text, size, bold) / 2.0;
        if w > dn * 0.8 {
            w = dn * 0.8;
        }
        if dn != 0.0 {
            self.r.v.base.lead1 = interp_point(point1, point2, 1.0 - w / dn);
        }
        let lead1 = self.r.v.base.lead1;
        self.set_bbox_pts(point1, point2, crate::elm::sources::CIRCLE_SIZE);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.r.v.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.white_color.clone()
        };
        d.set_color(&col);
        d.set_font(size, bold);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string(&text, self.r.v.base.x2, self.r.v.base.y2);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        self.draw_posts(d, ctx);
        let cc = self.update_dot_count(ctx);
        if !ctx.is_dragging() {
            self.draw_dots_range(d, ctx, point1, lead1, cc);
        }
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            // The original put a file picker here; a core has none.
            0 => {
                let label = if self.needs_device() {
                    "Load Audio File".to_string()
                } else {
                    self.rail_text()
                };
                Some(crate::elm::EditInfo::button("Load File", &label))
            }
            1 => Some(crate::elm::EditInfo::text("Max Voltage", self.max_voltage)),
            2 => Some(crate::elm::EditInfo::text(
                "Start Position (s)",
                self.start_position,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 1 {
            self.max_voltage = ei.value;
        }
        if n == 2 {
            self.start_position = ei.value;
        }
    }

    fn shortcut(&self) -> char {
        '\0'
    }
}

// ===========================================================================
// Dispatch
// ===========================================================================

/// Dump types this module builds itself.
///
/// The measurement and source elements this workstream also owns are built by
/// [`crate::elm::measure`] and [`crate::elm::sources`], which
/// [`create_ce`] forwards to; their type codes are in those modules'
/// `OWNED_TYPES`.
pub const OWNED_TYPES: &[i32] = &[
    'j' as i32,
    'O' as i32,
    173,
    175,
    176,
    177,
    181,
    203,
    206,
    211,
    350,
    374,
    411,
];

/// Class names `constructElement` accepts, as `(name, is_pnp)` for the JFET
/// pair and `None` for a plain constructor.
pub const OWNED_CLASSES: &[&str] = &[
    "JfetElm",
    "NJfetElm",
    "PJfetElm",
    "SCRElm",
    "DiacElm",
    "TriacElm",
    "TriodeElm",
    "VaractorElm",
    "TunnelDiodeElm",
    "ThermistorNTCElm",
    "LDRElm",
    "LampElm",
    "OutputElm",
    "AudioOutputElm",
    "AudioInputElm",
];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
        || crate::elm::sources::is_ported(tint)
        || crate::elm::measure::is_ported(tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    if let Some(k) = crate::elm::sources::kind_for_type(tint) {
        return Some(k);
    }
    if let Some(k) = crate::elm::measure::kind_for_type(tint) {
        return Some(k);
    }
    Some(match tint {
        x if x == 'j' as i32 => ElmKind::Jfet,
        x if x == 'O' as i32 => ElmKind::Output,
        173 => ElmKind::Triode,
        175 => ElmKind::TunnelDiode,
        176 => ElmKind::Varactor,
        177 => ElmKind::Scr,
        181 => ElmKind::Lamp,
        203 => ElmKind::Diac,
        206 => ElmKind::Triac,
        211 => ElmKind::AudioOutput,
        350 => ElmKind::ThermistorNtc,
        374 => ElmKind::Ldr,
        411 => ElmKind::AudioInput,
        _ => return None,
    })
}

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
    grid_size: i32,
) -> Option<Box<dyn Elm>> {
    // Elements owned by the neighbouring modules of this workstream. Each
    // returns `None` without consuming tokens when the type is not its own.
    if let Some(e) = crate::elm::sources::create_ce(tint, x1, y1, x2, y2, f, toks, models, grid_size)
    {
        return Some(e);
    }
    if let Some(e) = crate::elm::measure::create_ce(tint, x1, y1, x2, y2, f, toks, models, grid_size)
    {
        return Some(e);
    }

    let e: Box<dyn Elm> = match tint {
        x if x == 'j' as i32 => Box::new(JfetElm::undump(x1, y1, x2, y2, f, toks, models)),
        x if x == 'O' as i32 => Box::new(OutputElm::undump(x1, y1, x2, y2, f, toks)),
        173 => Box::new(TriodeElm::undump(x1, y1, x2, y2, f, toks)),
        175 => Box::new(TunnelDiodeElm::undump(x1, y1, x2, y2, f, toks)),
        176 => Box::new(VaractorElm::undump(x1, y1, x2, y2, f, toks, models)?),
        177 => Box::new(SCRElm::undump(x1, y1, x2, y2, f, toks, grid_size, models)),
        181 => Box::new(LampElm::undump(x1, y1, x2, y2, f, toks)),
        203 => Box::new(DiacElm::undump(x1, y1, x2, y2, f, toks, models)),
        206 => Box::new(TriacElm::undump(x1, y1, x2, y2, f, toks, grid_size, models)),
        211 => Box::new(AudioOutputElm::undump(x1, y1, x2, y2, f, toks)),
        350 => Box::new(ThermistorNTCElm::undump(x1, y1, x2, y2, f, toks)),
        374 => Box::new(LDRElm::undump(x1, y1, x2, y2, f, toks)),
        411 => Box::new(AudioInputElm::undump(x1, y1, x2, y2, f, toks)),
        _ => return None,
    };
    Some(e)
}

/// `constructElement` for this workstream's elements.
pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    Some(match name {
        "JfetElm" | "NJfetElm" => Box::new(JfetElm::new(x1, y1, false, models)) as Box<dyn Elm>,
        "PJfetElm" => Box::new(JfetElm::new(x1, y1, true, models)),
        "SCRElm" => Box::new(SCRElm::new(x1, y1)),
        "DiacElm" => Box::new(DiacElm::new(x1, y1)),
        "TriacElm" => Box::new(TriacElm::new(x1, y1)),
        "TriodeElm" => Box::new(TriodeElm::new(x1, y1)),
        "VaractorElm" => Box::new(VaractorElm::new(x1, y1, models)),
        "TunnelDiodeElm" => Box::new(TunnelDiodeElm::new(x1, y1)),
        "ThermistorNTCElm" => Box::new(ThermistorNTCElm::new(x1, y1)),
        "LDRElm" => Box::new(LDRElm::new(x1, y1)),
        "LampElm" => Box::new(LampElm::new(x1, y1)),
        "OutputElm" => Box::new(OutputElm::new(x1, y1)),
        "AudioOutputElm" => Box::new(AudioOutputElm::new(x1, y1)),
        "AudioInputElm" => Box::new(AudioInputElm::new(x1, y1)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::registry;
    use crate::parse::{dump_circuit, read_circuit};
    use crate::sim::Simulator;

    fn read_one(body: &str) -> Simulator {
        let mut sim = Simulator::new();
        read_circuit(&mut sim, body, 0);
        assert_eq!(sim.elms.len(), 1, "element not recognised: {body}");
        sim
    }

    /// `read -> dump -> read -> dump` must reach a fixed point. The first read
    /// goes through `registry::create_ce`, so the dispatch entry point is
    /// exercised too.
    fn assert_round_trips(body: &str) {
        let sim = read_one(body);
        let d1 = dump_circuit(&sim);
        let sim2 = read_one(&d1);
        let d2 = dump_circuit(&sim2);
        assert_eq!(d1, d2, "dump is not idempotent");
    }

    #[test]
    fn every_owned_type_round_trips() {
        assert_round_trips("j 0 0 64 64 0 -4 0.00125\n");
        assert_round_trips("O 0 0 64 0 1 1\n");
        assert_round_trips("173 0 0 64 0 0 93 680\n");
        assert_round_trips("175 0 0 64 0 0\n");
        assert_round_trips("176 0 0 64 0 0 0 4e-12\n");
        assert_round_trips("177 0 0 64 64 1 0 0 0.01 0.0082 50\n");
        assert_round_trips("181 0 0 64 0 0 300 100 120 0.4 0.4\n");
        assert_round_trips("203 0 0 64 0 0 500 1e8 30 0.01\n");
        assert_round_trips("206 0 0 64 64 0 0.01 0.0082 100 false\n");
        assert_round_trips("211 0 0 64 0 0 1 8000 1\n");
        assert_round_trips("350 0 0 64 0 0 10000 3605 -40 150 0.34 Temperature\n");
        assert_round_trips("411 0 0 64 0 0 1 5 0 0\n");
    }

    /// `LDRElm` is the one element whose dump is *not* a fixed point, and the
    /// original behaved the same way: `setPoints` derives `position` from the
    /// slider's integer value, and the slider is rebuilt from the loaded
    /// `position` as `(int)(position*100)`. Reloading a file therefore walks the
    /// slider down by one step (0.34 -> 0.3367 -> 0.3268 -> ...). This is
    /// recorded rather than corrected, because correcting it would make a
    /// reloaded circuit behave differently from the Java.
    #[test]
    fn ldr_position_drifts_on_reload_like_the_java() {
        let sim = read_one("374 0 0 64 0 0 0.34 Brightness\n");
        let first = dump_circuit(&sim);
        assert!(first.contains("0.3367"), "{first}");
        let sim2 = read_one(&first);
        let second = dump_circuit(&sim2);
        assert!(second.contains("0.3268"), "{second}");
    }

    #[test]
    fn every_owned_type_is_dispatched_and_mapped() {
        for t in OWNED_TYPES {
            assert!(is_ported(*t), "type {t} not ported");
            assert!(registry::is_ported(*t), "type {t} not registered");
            assert_eq!(
                registry::kind_for_type(*t),
                kind_for_type(*t),
                "type {t} mapped inconsistently"
            );
            assert!(kind_for_type(*t).is_some(), "type {t} has no kind");
        }
        // The delegated modules are visible through this one, because the
        // registry only calls three family modules.
        for t in crate::elm::sources::OWNED_TYPES {
            assert!(is_ported(*t) && registry::is_ported(*t), "source type {t}");
        }
        for t in crate::elm::measure::OWNED_TYPES {
            assert!(is_ported(*t) && registry::is_ported(*t), "measure type {t}");
        }
    }

    #[test]
    fn hierarchy_matches_the_java_classes() {
        use crate::elm::{is_a, ElmKind};
        assert!(is_a(ElmKind::Jfet, ElmKind::JfetElm));
        // `JfetElm extends MosfetElm` in the Java. This was false in an earlier
        // revision of the shared parent table, which is why `set_ground_node`'s
        // rail test misfired; the table now records it correctly.
        assert!(is_a(ElmKind::Jfet, ElmKind::MosfetElm));
        assert!(is_a(ElmKind::Jfet, ElmKind::Mosfet));
        assert!(is_a(ElmKind::NJfet, ElmKind::Jfet));
        assert!(is_a(ElmKind::Varactor, ElmKind::DiodeElm));
        assert!(is_a(ElmKind::Varactor, ElmKind::Diode));
        assert!(is_a(ElmKind::Diac, ElmKind::CircuitElm));
        assert!(!is_a(ElmKind::Diac, ElmKind::DiodeElm));
        assert!(is_a(ElmKind::AudioInput, ElmKind::RailElm));
        assert!(is_a(ElmKind::AudioInput, ElmKind::VoltageElm));
        assert!(is_a(ElmKind::AudioInput, ElmKind::Rail));
        assert!(is_a(ElmKind::Output, ElmKind::CircuitElm));
        assert!(is_a(ElmKind::Lamp, ElmKind::CircuitElm));
        // The alias is transparent: asking about either spelling of the same
        // Java class gives the same answer.
        for (concrete, alias) in [
            (ElmKind::Rail, ElmKind::RailElm),
            (ElmKind::Voltage, ElmKind::VoltageElm),
            (ElmKind::Diode, ElmKind::DiodeElm),
            (ElmKind::Mosfet, ElmKind::MosfetElm),
        ] {
            assert!(is_a(concrete, alias), "{concrete:?} should be {alias:?}");
            assert!(is_a(alias, concrete), "{alias:?} should be {concrete:?}");
        }
    }

    #[test]
    fn lamp_fields_round_trip_through_the_edit_dialog() {
        let sim = read_one("181 0 0 64 0 0 300 100 120 0.4 0.4\n");
        let mut e = sim.elms.into_iter().next().unwrap();
        let mut st = State::default();
        for (n, v) in [(0usize, 60.0), (1, 12.0), (2, 0.25), (3, 0.5)] {
            let ei = crate::elm::EditInfo::text("", v);
            e.set_edit_value(n, &ei, &mut st);
            assert_eq!(e.edit_info(n).unwrap().value, v, "row {n}");
        }
        // Non-positive values are ignored, as in the original.
        let ei = crate::elm::EditInfo::text("", 0.0);
        e.set_edit_value(0, &ei, &mut st);
        assert_eq!(e.edit_info(0).unwrap().value, 60.0);
        assert!(e.edit_info(4).is_none());
    }

    #[test]
    fn scr_fields_round_trip_through_the_edit_dialog() {
        let sim = read_one("177 0 0 64 64 1 0 0 0.01 0.0082 50\n");
        let mut e = sim.elms.into_iter().next().unwrap();
        let mut st = State::default();
        for (n, v) in [(0usize, 0.02), (1, 0.001), (2, 100.0)] {
            let ei = crate::elm::EditInfo::text("", v);
            e.set_edit_value(n, &ei, &mut st);
            assert_eq!(e.edit_info(n).unwrap().value, v, "row {n}");
        }
        let ei = crate::elm::EditInfo::text("", -1.0);
        e.set_edit_value(0, &ei, &mut st);
        assert_eq!(e.edit_info(0).unwrap().value, 0.02);
    }

    #[test]
    fn diac_and_triac_fields_round_trip() {
        let sim = read_one("203 0 0 64 0 0 500 1e8 30 0.01\n");
        let mut e = sim.elms.into_iter().next().unwrap();
        let mut st = State::default();
        for (n, v) in [(0usize, 1000.0), (1, 1e7), (2, 40.0), (3, 0.02)] {
            let ei = crate::elm::EditInfo::text("", v);
            e.set_edit_value(n, &ei, &mut st);
            assert_eq!(e.edit_info(n).unwrap().value, v, "row {n}");
        }

        let sim = read_one("206 0 0 64 64 0 0.01 0.0082 100 false\n");
        let mut e = sim.elms.into_iter().next().unwrap();
        for (n, v) in [(0usize, 0.05), (1, 0.004), (2, 200.0)] {
            let ei = crate::elm::EditInfo::text("", v);
            e.set_edit_value(n, &ei, &mut st);
            assert_eq!(e.edit_info(n).unwrap().value, v, "row {n}");
        }
    }

    #[test]
    fn triode_fields_round_trip_through_the_edit_dialog() {
        let sim = read_one("173 0 0 64 0 0 93 680\n");
        let mut e = sim.elms.into_iter().next().unwrap();
        let mut st = State::default();
        for (n, v) in [(0usize, 50.0), (1, 1000.0)] {
            let ei = crate::elm::EditInfo::text("", v);
            e.set_edit_value(n, &ei, &mut st);
            assert_eq!(e.edit_info(n).unwrap().value, v, "row {n}");
        }
        let ei = crate::elm::EditInfo::text("", -1.0);
        e.set_edit_value(0, &ei, &mut st);
        assert_eq!(e.edit_info(0).unwrap().value, 50.0);
    }

    #[test]
    fn output_scale_and_flag_round_trip() {
        let sim = read_one("O 0 0 64 0 0 0\n");
        let mut e = sim.elms.into_iter().next().unwrap();
        let mut st = State::default();
        let ei = crate::elm::EditInfo::checkbox("Show Voltage", 0.0, true);
        e.set_edit_value(0, &ei, &mut st);
        assert!(e.edit_info(0).unwrap().checked());
        let ei = crate::elm::EditInfo::choice("Scale", Vec::new(), 2);
        e.set_edit_value(1, &ei, &mut st);
        assert_eq!(e.edit_info(1).unwrap().selected(), 2);
        assert_eq!(e.dump(), "O 0 0 64 0 1 2");
    }

    #[test]
    fn thermistor_resistance_falls_with_temperature() {
        // Defaults: R25 = 10k, R50 = 3605, range -40..150 °C.
        let mut e = ThermistorNTCElm::new(0, 0);
        e.base.alloc(2);
        e.set_points();
        // The slider lands on 25 °C, where the model is exact by construction.
        assert_eq!(e.temperature, 25.0);
        assert_eq!(e.resistance, 10000.0);
        assert!((e.b25100 - 3931.9).abs() < 0.5, "B25/100 = {}", e.b25100);

        // Hotter slider: lower resistance, by the B-parameter equation.
        e.slider_value = 90;
        e.set_points();
        assert!(e.temperature > 100.0);
        let t = e.temperature;
        let t25 = 273.15 + 25.0;
        let expect = (10000.0 * (e.b25100 * ((1.0 / (t + 273.15)) - (1.0 / t25))).exp() + 0.5)
            .floor();
        assert_eq!(e.resistance, expect);
        assert!(e.resistance < 1000.0, "R = {}", e.resistance);

        // Cold slider: higher resistance.
        e.slider_value = 0;
        e.set_points();
        assert_eq!(e.temperature, -39.0);
        assert!(e.resistance > 300_000.0, "R = {}", e.resistance);
    }

    #[test]
    fn thermistor_editable_fields_refresh_the_resistance() {
        let sim = read_one("350 0 0 64 0 0 10000 3605 -40 150 0.34 Temperature\n");
        let mut e = sim.elms.into_iter().next().unwrap();
        let mut st = State::default();
        let ei = crate::elm::EditInfo::text("", 4700.0);
        e.set_edit_value(0, &ei, &mut st);
        assert_eq!(e.edit_info(0).unwrap().value, 4700.0);
        assert_eq!(e.edit_info(1).unwrap().value, 3605.0);
        // R25 changed, so the info panel's resistance line follows.
        let mut arr = vec![String::new(); crate::elm::INFO_LEN];
        e.get_info(&mut arr);
        assert!(arr[3].starts_with("R = "));

        let mut ei = crate::elm::EditInfo::text("Slider Text", 0.0);
        ei.text = Some("Heat".to_string());
        e.set_edit_value(4, &ei, &mut st);
        assert_eq!(e.edit_info(4).unwrap().text_value().as_deref(), Some("Heat"));
    }

    #[test]
    fn ldr_resistance_falls_with_light() {
        let mut e = LDRElm::new(0, 0);
        e.base.alloc(2);
        e.set_points();
        // Lux = 10000 * position + 0.1, R = (maxLux - lux + 1) * 10.
        assert_eq!(e.resistance, 66339.0);
        let dark = e.resistance;
        e.slider_value = 90;
        e.set_points();
        assert!(e.resistance < dark, "{} vs {dark}", e.resistance);
        assert_eq!(e.resistance, 10899.0);
        e.slider_value = 0;
        e.set_points();
        assert!(e.resistance > dark);
        // Fully bright: the smallest modelled resistance.
        e.slider_value = 100;
        e.set_points();
        assert_eq!(e.resistance, 999.0);
    }

    #[test]
    fn tunnel_diode_has_a_negative_differential_resistance_region() {
        let peak = TunnelDiodeElm::current_at(0.1);
        let mid = TunnelDiodeElm::current_at(0.2);
        let valley = TunnelDiodeElm::current_at(0.3);
        assert!(
            (peak - 4.727e-3).abs() / 4.727e-3 < 0.02,
            "peak current {peak}"
        );
        assert!(
            (mid - 3.515e-3).abs() / 3.515e-3 < 0.02,
            "current at 0.2 V {mid}"
        );
        assert!(
            (valley - 1.998e-3).abs() / 1.998e-3 < 0.02,
            "valley current {valley}"
        );
        // The defining property: current *falls* as the voltage rises.
        assert!(peak > mid && mid > valley, "{peak} {mid} {valley}");
        // and rises again once the ordinary junction takes over.
        assert!(
            TunnelDiodeElm::current_at(0.5) > valley,
            "the junction term takes over again after the valley"
        );
        // Zero bias carries no current.
        assert!(TunnelDiodeElm::current_at(0.0).abs() < 1e-12);
    }

    #[test]
    fn tunnel_diode_limits_the_iteration_step_to_one_volt() {
        let e = TunnelDiodeElm::new(0, 0);
        assert_eq!(e.limit_step(10.0, 0.0), 1.0);
        assert_eq!(e.limit_step(-10.0, 0.0), -1.0);
        assert_eq!(e.limit_step(0.5, 0.0), 0.5);
    }

    #[test]
    fn snap_grid_rounds_to_the_nearest_grid_pitch() {
        // (x + gridSize/2) & ~(gridSize-1)
        assert_eq!(snap_grid(96, 16), 96);
        assert_eq!(snap_grid(97, 16), 96);
        assert_eq!(snap_grid(105, 16), 112);
        assert_eq!(snap_grid(94, 16), 96);
        assert_eq!(snap_grid(12, 8), 16);
        assert_eq!(snap_grid(10, 8), 8);
        assert_eq!(snap_grid(12, 0), 12);
    }

    #[test]
    fn audio_output_records_one_sample_per_sample_step() {
        let mut e = AudioOutputElm::new(0, 0);
        e.base.alloc(1);
        e.sampling_rate = 1000;
        e.duration = 1.0;
        e.set_data_count();
        assert_eq!(e.data_count, 1000);
        assert!((e.sample_step - 1e-3).abs() < 1e-12);
        assert!(e.needs_device());
        e.base.volts[0] = 2.0;
        let mut st = State::default();
        // Advance a millisecond in 5 µs steps: exactly one sample is taken and
        // it is the mean of the samples in that window.
        for i in 0..=200 {
            st.t = i as f64 * 5e-6;
            e.step_finished(&mut st);
        }
        assert_eq!(e.sample_count(), 1);
        assert!((e.data[0] - 2.0).abs() < 1e-12);
        assert!(!e.needs_device() || e.has_data());
    }

    #[test]
    fn audio_output_play_refuses_short_recordings() {
        let mut e = AudioOutputElm::new(0, 0);
        e.base.alloc(1);
        e.sampling_rate = 8000;
        e.set_data_count();
        assert!(e.play_samples().is_none(), "not enough data yet");
        // 0.05 s of samples is the threshold.
        e.data_ptr = 8000 / 20;
        e.data_full = false;
        let (samples, rate) = e.play_samples().expect("long enough");
        assert_eq!(rate, 8000);
        assert_eq!(samples.len(), 8000 / 20);
    }

    #[test]
    fn audio_input_is_silent_until_a_file_is_loaded() {
        let mut e = AudioInputElm::new(0, 0);
        e.r.v.base.alloc(1);
        assert!(e.needs_device());
        assert_eq!(e.get_voltage(), 0.0);
        // A ramp sampled at 1000 Hz, played back at 5 V full scale.
        let data: Vec<f64> = (0..100).map(|i| i as f64 / 100.0).collect();
        e.set_data(Some("ramp".to_string()), data, 1000, 7);
        assert!(!e.needs_device());
        assert_eq!(e.rail_text(), "ramp");
        e.time_offset = 0.010; // sample 10
        assert!((e.get_voltage() - 0.10 * 5.0).abs() < 1e-9);
        e.step_finished(&mut State {
            time_step: 0.001,
            ..State::default()
        });
        assert!((e.time_offset - 0.011).abs() < 1e-12);
    }

    #[test]
    fn audio_input_playback_wraps_at_the_end_of_the_file() {
        let mut e = AudioInputElm::new(0, 0);
        e.r.v.base.alloc(1);
        e.set_data(None, vec![0.5; 100], 1000, 1);
        e.time_offset = 1.0; // way past the end
        assert_eq!(e.get_voltage(), 0.5 * 5.0);
        assert_eq!(e.time_offset, 0.0, "wraps back to the start");
    }
}

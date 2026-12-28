// SPDX-License-Identifier: GPL-2.0-or-later
//! Resistors, capacitors and inductors — a port of CircuitJS1's
//! `ResistorElm`, `CapacitorElm`, `PolarCapacitorElm`, `Inductor` and
//! `InductorElm` (Copyright (C) Paul Falstad and Iain Sharp).

use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{draw_thick_line, Elm, ElmKind};
use crate::geom::{distance, interp_point, interp_point2, Point};
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

/// `ResistorElm`.
pub struct ResistorElm {
    pub base: crate::elm::Base,
    pub resistance: f64,
}

impl ResistorElm {
    pub fn new(x: i32, y: i32) -> Self {
        ResistorElm {
            base: crate::elm::Base::at(x, y),
            resistance: 1000.0,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        Some(ResistorElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            resistance: toks.next_f64()?,
        })
    }
}

impl Elm for ResistorElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Resistor
    }
    fn dump_type(&self) -> i32 {
        'r' as i32
    }

    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.resistance)
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(32);
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_resistor(n0, n1, self.resistance);
        if self.resistance > 0.0 && self.resistance <= 1e5 {
            st.pin_traces.note_resistor(n0, n1);
        }
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let (v0, v1) = (self.base.volts[0], self.base.volts[1]);
        self.base.current = (v0 - v1) / self.resistance;
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "resistor".to_string();
        crate::elm::basic_info(self, arr);
        arr[3] = format!(
            "R = {}",
            units::get_unit_text(self.resistance, units::OHM_STRING)
        );
        arr[4] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
    }

    fn get_scope_text(&self, _v: i32) -> String {
        format!(
            "resistor, {}",
            units::get_unit_text(self.resistance, units::OHM_STRING)
        )
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hs = 6i32;
        let (point1, point2, lead1, lead2) = (
            self.base.point1,
            self.base.point2,
            self.base.lead1,
            self.base.lead2,
        );
        self.set_bbox_pts(point1, point2, hs as f64);
        self.draw2leads(d, ctx);

        let len = distance(lead1, lead2);
        if len == 0.0 {
            return;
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
        let hl = self.needs_highlight(ctx);
        if ctx.s.volts_check {
            let c0 = ctx.voltage_color(self.base.volts[0], hl);
            let c1 = ctx.voltage_color(self.base.volts[1], hl);
            d.set_stroke_gradient(0.0, 0.0, len, 0.0, &c0, &c1);
        } else if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        if !ctx.s.euro_resistors {
            let mut prev = Point::new(0, 0);
            for i in 0..4 {
                let p1 = Point::new((((1 + 4 * i) as f64) * len / 16.0) as i32, hs);
                let p2 = Point::new((((3 + 4 * i) as f64) * len / 16.0) as i32, -hs);
                d.draw_line(prev.x, prev.y, p1.x, p1.y);
                d.draw_line(p1.x, p1.y, p2.x, p2.y);
                prev = p2;
            }
            d.draw_line(prev.x, prev.y, len as i32, 0);
        } else {
            d.draw_rect(0, -hs, len as i32, 2 * hs);
        }
        d.restore();
        if ctx.s.show_values {
            let s = units::get_short_unit_text(self.resistance, "");
            self.draw_values(d, ctx, &s, (hs + 2) as f64);
        }
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n != 0 {
            return None;
        }
        Some(crate::elm::EditInfo::text(
            "Resistance (ohms)",
            self.resistance,
        ))
    }

    fn set_edit_value(&mut self, _n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if ei.value > 0.0 {
            self.resistance = ei.value;
        }
    }

    fn shortcut(&self) -> char {
        'r'
    }
}

/// `CapacitorElm`.
pub struct CapacitorElm {
    pub base: crate::elm::Base,
    pub capacitance: f64,
    pub comp_resistance: f64,
    pub voltdiff: f64,
    pub initial_voltage: f64,
    pub cur_source_value: f64,
    /// Set by `PolarCapacitorElm` to draw the curved plate.
    pub plate_points: Option<Vec<Point>>,
    pub plate1: [Point; 2],
    pub plate2: [Point; 2],
}

/// `CapacitorElm.FLAG_BACK_EULER`.
pub const CAP_FLAG_BACK_EULER: i32 = 2;

impl CapacitorElm {
    pub fn new(x: i32, y: i32) -> Self {
        CapacitorElm {
            base: crate::elm::Base::at(x, y),
            capacitance: 1e-5,
            comp_resistance: 0.0,
            voltdiff: 0.0,
            initial_voltage: 1e-3,
            cur_source_value: 0.0,
            plate_points: None,
            plate1: [Point::new(0, 0); 2],
            plate2: [Point::new(0, 0); 2],
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let capacitance = toks.next_f64()?;
        let voltdiff = toks.next_f64()?;
        let initial_voltage = toks.next_f64().unwrap_or(1e-3);
        Some(CapacitorElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            capacitance,
            comp_resistance: 0.0,
            voltdiff,
            initial_voltage,
            cur_source_value: 0.0,
            plate_points: None,
            plate1: [Point::new(0, 0); 2],
            plate2: [Point::new(0, 0); 2],
        })
    }

    pub fn is_trapezoidal(&self) -> bool {
        self.base.flags & CAP_FLAG_BACK_EULER == 0
    }
}

impl Elm for CapacitorElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Capacitor
    }
    fn dump_type(&self) -> i32 {
        'c' as i32
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {}",
            self.dump_base(),
            self.capacitance,
            self.voltdiff,
            self.initial_voltage
        )
    }

    fn set_points(&mut self) {
        self.base_set_points();
        let dn = self.base.dn;
        let f = (dn / 2.0 - 4.0) / dn;
        self.base.lead1 = interp_point(self.base.point1, self.base.point2, f);
        self.base.lead2 = interp_point(self.base.point1, self.base.point2, 1.0 - f);
        let (a, b) = interp_point2(self.base.point1, self.base.point2, f, 12.0);
        self.plate1 = [a, b];
        let (a, b) = interp_point2(self.base.point1, self.base.point2, 1.0 - f, 12.0);
        self.plate2 = [a, b];
    }

    fn set_node_voltage(&mut self, n: usize, v: f64, st: &mut State) {
        self.base.volts[n] = v;
        self.voltdiff = self.base.volts[0] - self.base.volts[1];
        self.calculate_current(st);
    }

    fn reset(&mut self) {
        let n = self.post_count() + self.internal_node_count();
        for i in 0..n.min(self.base.volts.len()) {
            self.base.volts[i] = 0.0;
        }
        self.base.curcount = 0.0;
        self.base.current = 0.0;
        self.cur_source_value = 0.0;
        // Put a small charge on caps when reset to start oscillators.
        self.voltdiff = self.initial_voltage;
    }

    fn shorted(&mut self, _st: &mut State) {
        let n = self.post_count() + self.internal_node_count();
        for i in 0..n.min(self.base.volts.len()) {
            self.base.volts[i] = 0.0;
        }
        self.base.curcount = 0.0;
        self.voltdiff = 0.0;
        self.base.current = 0.0;
        self.cur_source_value = 0.0;
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        if st.dc_analysis {
            // When finding the DC operating point, replace the cap with a
            // 100 M resistor.
            st.stamp_resistor(n0, n1, 1e8);
            self.cur_source_value = 0.0;
            return;
        }
        // Capacitor companion model using trapezoidal approximation (Norton
        // equivalent): a current source in parallel with a resistor.
        self.comp_resistance = if self.is_trapezoidal() {
            st.time_step / (2.0 * self.capacitance)
        } else {
            st.time_step / self.capacitance
        };
        st.stamp_resistor(n0, n1, self.comp_resistance);
        st.stamp_right_side_changes(n0);
        st.stamp_right_side_changes(n1);
    }

    fn start_iteration(&mut self, _st: &mut State) {
        if self.is_trapezoidal() {
            self.cur_source_value = -self.voltdiff / self.comp_resistance - self.base.current;
        } else {
            self.cur_source_value = -self.voltdiff / self.comp_resistance;
        }
    }

    fn calculate_current(&mut self, st: &mut State) {
        let voltdiff = self.base.volts[0] - self.base.volts[1];
        if st.dc_analysis {
            self.base.current = voltdiff / 1e8;
            return;
        }
        // compResistance is checked because this can be called before stamp(),
        // which would otherwise cause infinite current.
        if self.comp_resistance > 0.0 {
            self.base.current = voltdiff / self.comp_resistance + self.cur_source_value;
        }
    }

    fn do_step(&mut self, st: &mut State) {
        if st.dc_analysis {
            return;
        }
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        st.stamp_current_source(n0, n1, self.cur_source_value);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "capacitor".to_string();
        crate::elm::basic_info(self, arr);
        arr[3] = format!("C = {}", units::get_unit_text(self.capacitance, "F"));
        arr[4] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
    }

    fn get_scope_text(&self, _v: i32) -> String {
        format!("capacitor, {}", units::get_unit_text(self.capacitance, "F"))
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hs = 12;
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox_pts(point1, point2, hs as f64);

        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        let lead1 = self.base.lead1;
        draw_thick_line(d, point1, lead1);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        draw_thick_line(d, self.plate1[0], self.plate1[1]);
        if ctx.s.power_check {
            d.set_color(&crate::color::Color::GRAY);
        }

        let c = ctx.voltage_color(self.base.volts[1], hl);
        d.set_color(&c);
        let lead2 = self.base.lead2;
        draw_thick_line(d, point2, lead2);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        match &self.plate_points {
            None => draw_thick_line(d, self.plate2[0], self.plate2[1]),
            Some(pp) => {
                for i in 0..7 {
                    if i + 1 < pp.len() {
                        draw_thick_line(d, pp[i], pp[i + 1]);
                    }
                }
            }
        }

        let cc = self.update_dot_count(ctx);
        if !ctx.is_dragging() {
            self.draw_dots_range(d, ctx, point1, lead1, cc);
            self.draw_dots_range(d, ctx, point2, lead2, -cc);
        }
        self.draw_posts(d, ctx);
        if ctx.s.show_values {
            let s = units::get_short_unit_text(self.capacitance, "F");
            self.draw_values(d, ctx, &s, hs as f64);
        }
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Capacitance (F)",
                self.capacitance,
            )),
            1 => Some(crate::elm::EditInfo::checkbox(
                "Trapezoidal Approximation",
                0.0,
                self.is_trapezoidal(),
            )),
            2 => Some(crate::elm::EditInfo::text(
                "Initial Voltage (on Reset)",
                self.initial_voltage,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 && ei.value > 0.0 {
            self.capacitance = ei.value;
        }
        if n == 1 {
            if ei.checked() {
                self.base.flags &= !CAP_FLAG_BACK_EULER;
            } else {
                self.base.flags |= CAP_FLAG_BACK_EULER;
            }
        }
        if n == 2 {
            self.initial_voltage = ei.value;
        }
    }

    fn shortcut(&self) -> char {
        'c'
    }
}

/// `PolarCapacitorElm`.
pub struct PolarCapacitorElm {
    pub cap: CapacitorElm,
    pub max_negative_voltage: f64,
    pub plus_point: Point,
}

impl PolarCapacitorElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut c = CapacitorElm::new(x, y);
        c.plate_points = Some(vec![Point::new(0, 0); 8]);
        PolarCapacitorElm {
            cap: c,
            max_negative_voltage: 1.0,
            plus_point: Point::new(0, 0),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let mut c = CapacitorElm::undump(x1, y1, x2, y2, f, toks)?;
        let max_negative_voltage = toks.next_f64()?;
        c.plate_points = Some(vec![Point::new(0, 0); 8]);
        Some(PolarCapacitorElm {
            cap: c,
            max_negative_voltage,
            plus_point: Point::new(0, 0),
        })
    }
}

impl Elm for PolarCapacitorElm {
    fn base(&self) -> &crate::elm::Base {
        &self.cap.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.cap.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::PolarCapacitor
    }
    fn dump_type(&self) -> i32 {
        209
    }

    fn dump(&self) -> String {
        // `super.dump()` dispatched on the overridden getDumpType, so the
        // capacitor fields are written under the 209 type code.
        let b = &self.cap.base;
        format!(
            "209 {} {} {} {} {} {} {} {}",
            b.x,
            b.y,
            b.x2,
            b.y2,
            b.flags,
            self.cap.capacitance,
            self.cap.voltdiff,
            self.cap.initial_voltage,
        ) + &format!(" {}", self.max_negative_voltage)
    }

    fn set_points(&mut self) {
        self.cap.set_points();
        let dn = self.cap.base.dn;
        let f = (dn / 2.0 - 4.0) / dn;
        let (p20, p21) = (self.cap.plate2[0], self.cap.plate2[1]);
        let mut pts = Vec::with_capacity(8);
        for i in 0..=7 {
            let q = (i as f64 - 3.5) / 3.5;
            let off = 5.0 * (1.0 - (1.0 - q * q).sqrt());
            pts.push(crate::geom::interp_point_offset(
                p20,
                p21,
                i as f64 / 7.0,
                off,
            ));
        }
        self.cap.plate_points = Some(pts);
        let dsign = self.cap.base.dsign as f64;
        let mut pp = crate::geom::interp_point_offset(
            self.cap.base.point1,
            self.cap.base.point2,
            f - 8.0 / dn,
            -10.0 * dsign,
        );
        if self.cap.base.y2 > self.cap.base.y {
            pp.y += 4;
        }
        if self.cap.base.y > self.cap.base.y2 {
            pp.y += 3;
        }
        self.plus_point = pp;
    }

    fn set_node_voltage(&mut self, n: usize, v: f64, st: &mut State) {
        self.cap.set_node_voltage(n, v, st);
    }
    fn reset(&mut self) {
        self.cap.reset();
    }
    fn shorted(&mut self, st: &mut State) {
        self.cap.shorted(st);
    }
    fn stamp(&mut self, st: &mut State) {
        self.cap.stamp(st);
    }
    fn start_iteration(&mut self, st: &mut State) {
        self.cap.start_iteration(st);
    }
    fn calculate_current(&mut self, st: &mut State) {
        self.cap.calculate_current(st);
    }
    fn do_step(&mut self, st: &mut State) {
        self.cap.do_step(st);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        self.cap.get_info(arr);
        arr[0] = "capacitor (polarized)".to_string();
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.cap.draw(d, ctx);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        let (size, bold) = ctx.s.units_font;
        d.set_font(size, bold);
        let w = ctx.measure("+", size, bold);
        d.draw_string("+", self.plus_point.x - (w / 2.0) as i32, self.plus_point.y);
    }

    fn step_finished(&mut self, st: &mut State) {
        let v = self.cap.base.volts[0] - self.cap.base.volts[1];
        if v < 0.0 && v < -self.max_negative_voltage {
            st.stop_message = Some("capacitor exceeded max reverse voltage".to_string());
        }
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n == 2 {
            return Some(crate::elm::EditInfo::text(
                "Max Reverse Voltage",
                self.max_negative_voltage,
            ));
        }
        self.cap.edit_info(n)
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        if n == 2 {
            if ei.value >= 0.0 {
                self.max_negative_voltage = ei.value;
            }
            return;
        }
        self.cap.set_edit_value(n, ei, st);
    }

    fn shortcut(&self) -> char {
        'C'
    }
}

/// `Inductor.java` — the companion-model helper embedded in `InductorElm`.
pub struct Inductor {
    pub inductance: f64,
    pub comp_resistance: f64,
    pub current: f64,
    pub cur_source_value: f64,
    pub flags: i32,
}

impl Inductor {
    pub fn new() -> Self {
        Inductor {
            inductance: 0.0,
            comp_resistance: 0.0,
            current: 0.0,
            cur_source_value: 0.0,
            flags: 0,
        }
    }

    pub fn setup(&mut self, ic: f64, cr: f64, f: i32) {
        self.inductance = ic;
        self.current = cr;
        self.flags = f;
    }

    pub fn is_trapezoidal(&self) -> bool {
        self.flags & CAP_FLAG_BACK_EULER == 0
    }

    pub fn reset(&mut self) {
        self.current = 0.0;
        self.cur_source_value = 0.0;
    }

    pub fn stamp(&mut self, n0: i32, n1: i32, st: &mut State) {
        self.comp_resistance = if self.is_trapezoidal() {
            2.0 * self.inductance / st.time_step
        } else {
            self.inductance / st.time_step
        };
        st.stamp_resistor(n0, n1, self.comp_resistance);
        st.stamp_right_side_changes(n0);
        st.stamp_right_side_changes(n1);
    }

    pub fn start_iteration(&mut self, voltdiff: f64) {
        if self.is_trapezoidal() {
            self.cur_source_value = voltdiff / self.comp_resistance + self.current;
        } else {
            self.cur_source_value = self.current;
        }
    }

    pub fn calculate_current(&mut self, voltdiff: f64) -> f64 {
        if self.comp_resistance > 0.0 {
            self.current = voltdiff / self.comp_resistance + self.cur_source_value;
        }
        self.current
    }

    pub fn do_step(&mut self, n0: i32, n1: i32, st: &mut State) {
        st.stamp_current_source(n0, n1, self.cur_source_value);
    }
}

impl Default for Inductor {
    fn default() -> Self {
        Inductor::new()
    }
}

/// `InductorElm`.
pub struct InductorElm {
    pub base: crate::elm::Base,
    pub ind: Inductor,
    pub inductance: f64,
}

impl InductorElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut ind = Inductor::new();
        ind.setup(1.0, 0.0, 0);
        InductorElm {
            base: crate::elm::Base::at(x, y),
            ind,
            inductance: 1.0,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let inductance = toks.next_f64()?;
        let current = toks.next_f64()?;
        let mut base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        // `dump` serialises `base.current`, so the file's value has to land
        // there as well as in the companion model. The Java constructor assigns
        // `current` (CircuitElm's field) and then passes it to `ind.setup`;
        // writing only the companion model made a saved inductor current vanish
        // on the first dump and change the circuit's subsequent behaviour.
        base.current = current;
        let mut ind = Inductor::new();
        ind.setup(inductance, current, f);
        Some(InductorElm {
            base,
            ind,
            inductance,
        })
    }
}

impl Elm for InductorElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Inductor
    }
    fn dump_type(&self) -> i32 {
        'l' as i32
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.dump_base(),
            self.inductance,
            self.base.current
        )
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(32);
    }

    fn reset(&mut self) {
        for i in 0..self.base.volts.len() {
            self.base.volts[i] = 0.0;
        }
        self.base.current = 0.0;
        self.base.curcount = 0.0;
        self.ind.reset();
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        self.ind.stamp(n0, n1, st);
    }

    fn start_iteration(&mut self, _st: &mut State) {
        let v = self.base.volts[0] - self.base.volts[1];
        self.ind.start_iteration(v);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        let v = self.base.volts[0] - self.base.volts[1];
        self.base.current = self.ind.calculate_current(v);
    }

    fn do_step(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        self.ind.do_step(n0, n1, st);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "inductor".to_string();
        crate::elm::basic_info(self, arr);
        arr[3] = format!("L = {}", units::get_unit_text(self.inductance, "H"));
        arr[4] = format!("P = {}", units::get_unit_text(self.get_power(), "W"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (v0, v1) = (self.base.volts[0], self.base.volts[1]);
        let hs = 8;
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
        self.draw_coil(d, ctx, 8, lead1, lead2, v0, v1);
        if ctx.s.show_values {
            let s = units::get_short_unit_text(self.inductance, "H");
            self.draw_values(d, ctx, &s, hs as f64);
        }
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Inductance (H)",
                self.inductance,
            )),
            1 => Some(crate::elm::EditInfo::checkbox(
                "Trapezoidal Approximation",
                0.0,
                self.ind.is_trapezoidal(),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 && ei.value > 0.0 {
            self.inductance = ei.value;
        }
        if n == 1 {
            if ei.checked() {
                self.base.flags &= !CAP_FLAG_BACK_EULER;
            } else {
                self.base.flags |= CAP_FLAG_BACK_EULER;
            }
        }
        self.ind
            .setup(self.inductance, self.base.current, self.base.flags);
    }

    fn shortcut(&self) -> char {
        'L'
    }
}

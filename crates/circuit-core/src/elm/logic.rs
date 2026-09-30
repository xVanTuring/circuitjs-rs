// SPDX-License-Identifier: GPL-2.0-or-later
//! Logic gates — a port of CircuitJS1's `GateElm`, `AndGateElm`,
//! `NandGateElm`, `OrGateElm`, `NorGateElm`, `XorGateElm` and `InverterElm`
//! (Copyright (C) Paul Falstad and Iain Sharp).
//!
//! The Java hierarchy is flattened: `GateElm` carries a [`GateKind`] and
//! returns the matching [`ElmKind`], which keeps `is_a` and the dump types
//! identical while avoiding one struct per subclass.

use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{draw_thick_circle, draw_thick_line, Elm, ElmKind};
use crate::geom::{interp_point, interp_point2, Point};
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

const GATE_FLAG_SMALL: i32 = 1;
const GATE_FLAG_SCHMITT: i32 = 2;

/// The original's `static double lastHighVoltage`.
pub static LAST_HIGH_VOLTAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn last_high_voltage_get() -> f64 {
    let bits = LAST_HIGH_VOLTAGE.load(std::sync::atomic::Ordering::Relaxed);
    if bits == 0 {
        5.0
    } else {
        f64::from_bits(bits)
    }
}

fn last_high_voltage_set(v: f64) {
    LAST_HIGH_VOLTAGE.store(v.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// Which gate function a [`GateElm`] computes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GateKind {
    And,
    Nand,
    Or,
    Nor,
    Xor,
}

impl GateKind {
    fn is_inverting(self) -> bool {
        matches!(self, GateKind::Nand | GateKind::Nor)
    }
    fn gate_name(self) -> &'static str {
        match self {
            GateKind::And => "AND gate",
            GateKind::Nand => "NAND gate",
            GateKind::Or => "OR gate",
            GateKind::Nor => "NOR gate",
            GateKind::Xor => "XOR gate",
        }
    }
    fn gate_text(self) -> &'static str {
        match self {
            GateKind::And | GateKind::Nand => "&",
            GateKind::Xor => "=1",
            _ => "≥1",
        }
    }
    fn dump_type(self) -> i32 {
        match self {
            GateKind::And => 150,
            GateKind::Nand => 151,
            GateKind::Or => 152,
            GateKind::Nor => 153,
            GateKind::Xor => 154,
        }
    }
    fn kind(self) -> ElmKind {
        match self {
            GateKind::And => ElmKind::AndGate,
            GateKind::Nand => ElmKind::NandGate,
            GateKind::Or => ElmKind::OrGate,
            GateKind::Nor => ElmKind::NorGate,
            GateKind::Xor => ElmKind::XorGate,
        }
    }
}

/// `GateElm`.
pub struct GateElm {
    pub base: crate::elm::Base,
    pub gate: GateKind,
    pub input_count: usize,
    pub last_output: bool,
    pub high_voltage: f64,
    pub gsize: i32,
    pub gwidth: i32,
    pub gwidth2: i32,
    pub gheight: i32,
    pub hs2: i32,
    pub ww: i32,
    pub in_posts: Vec<Point>,
    pub in_gates: Vec<Point>,
    pub input_states: Vec<bool>,
    pub gate_poly: crate::geom::Polygon,
    pub schmitt_poly: Option<crate::geom::Polygon>,
    pub pcircle: Point,
    pub line_points: Option<Vec<Point>>,
    pub oscillation_count: i32,
    pub last_output_voltage: f64,
}

impl GateElm {
    pub fn new(x: i32, y: i32, gate: GateKind, grid_size: i32) -> Self {
        let high_voltage = last_high_voltage_get();
        let mut e = GateElm {
            base: crate::elm::Base::at(x, y),
            gate,
            input_count: 2,
            last_output: false,
            high_voltage,
            gsize: 0,
            gwidth: 0,
            gwidth2: 0,
            gheight: 0,
            hs2: 0,
            ww: 0,
            in_posts: Vec::new(),
            in_gates: Vec::new(),
            input_states: Vec::new(),
            gate_poly: crate::geom::Polygon::new(),
            schmitt_poly: None,
            pcircle: Point::new(0, 0),
            line_points: None,
            oscillation_count: 0,
            last_output_voltage: 0.0,
        };
        e.base.no_diagonal = true;
        e.set_size(if grid_size == 8 { 1 } else { 2 });
        e
    }

    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        gate: GateKind,
    ) -> Option<Self> {
        let input_count = toks.next_i32()? as usize;
        let last_output_voltage = toks.next_f64()?;
        let mut high_voltage = 5.0;
        if let Some(h) = toks.next_f64() {
            high_voltage = h;
        }
        let mut e = GateElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            gate,
            input_count,
            last_output: last_output_voltage > high_voltage * 0.5,
            high_voltage,
            gsize: 0,
            gwidth: 0,
            gwidth2: 0,
            gheight: 0,
            hs2: 0,
            ww: 0,
            in_posts: Vec::new(),
            in_gates: Vec::new(),
            input_states: Vec::new(),
            gate_poly: crate::geom::Polygon::new(),
            schmitt_poly: None,
            pcircle: Point::new(0, 0),
            line_points: None,
            oscillation_count: 0,
            last_output_voltage: 0.0,
        };
        e.base.no_diagonal = true;
        e.set_size(if f & GATE_FLAG_SMALL != 0 { 1 } else { 2 });
        Some(e)
    }

    fn is_inverting(&self) -> bool {
        self.gate.is_inverting()
    }

    fn set_size(&mut self, s: i32) {
        self.gsize = s;
        self.gwidth = 7 * s;
        self.gwidth2 = 14 * s;
        self.gheight = 8 * s;
        self.base.flags &= !GATE_FLAG_SMALL;
        if s == 1 {
            self.base.flags |= GATE_FLAG_SMALL;
        }
    }

    fn has_schmitt_inputs(&self) -> bool {
        self.base.flags & GATE_FLAG_SCHMITT != 0
    }

    fn get_input(&mut self, x: usize) -> bool {
        if !self.has_schmitt_inputs() {
            return self.base.volts[x] > self.high_voltage * 0.5;
        }
        let res = self.base.volts[x]
            > self.high_voltage
                * if self.input_states.get(x).copied().unwrap_or(false) {
                    0.35
                } else {
                    0.55
                };
        if x < self.input_states.len() {
            self.input_states[x] = res;
        }
        res
    }

    fn calc_function(&mut self) -> bool {
        match self.gate {
            GateKind::And | GateKind::Nand => {
                let mut f = true;
                for i in 0..self.input_count {
                    f &= self.get_input(i);
                }
                f
            }
            GateKind::Xor => {
                let mut f = false;
                for i in 0..self.input_count {
                    f ^= self.get_input(i);
                }
                f
            }
            _ => {
                let mut f = false;
                for i in 0..self.input_count {
                    f |= self.get_input(i);
                }
                f
            }
        }
    }
}

impl Elm for GateElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        self.gate.kind()
    }
    fn dump_type(&self) -> i32 {
        self.gate.dump_type()
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {}",
            self.dump_base(),
            self.input_count,
            self.base.volts[self.input_count],
            self.high_voltage
        )
    }

    fn post_count(&self) -> usize {
        self.input_count + 1
    }

    fn post(&self, n: usize) -> Point {
        if n == self.input_count {
            return self.base.point2;
        }
        self.in_posts.get(n).copied().unwrap_or(self.base.point1)
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn set_points(&mut self) {
        self.base_set_points();
        if self.in_posts.len() != self.input_count {
            self.in_posts = vec![Point::new(0, 0); self.input_count];
            self.in_gates = vec![Point::new(0, 0); self.input_count];
            self.input_states = vec![false; self.input_count];
        }
        let dn = self.base.dn;
        let hs = self.gheight;
        self.ww = self.gwidth2;
        if self.ww as f64 > dn / 2.0 {
            self.ww = (dn / 2.0) as i32;
        }
        if self.is_inverting() && (self.ww + 8) as f64 > dn / 2.0 {
            self.ww = (dn / 2.0 - 8.0) as i32;
        }
        self.calc_leads(self.ww * 2);
        self.alloc_nodes();
        let mut i0 = -(self.input_count as i32) / 2;
        for i in 0..self.input_count {
            if i0 == 0 && self.input_count % 2 == 0 {
                i0 += 1;
            }
            self.in_posts[i] = crate::geom::interp_point_offset(
                self.base.point1,
                self.base.point2,
                0.0,
                (hs * i0) as f64,
            );
            self.in_gates[i] = crate::geom::interp_point_offset(
                self.base.lead1,
                self.base.lead2,
                0.0,
                (hs * i0) as f64,
            );
            self.base.volts[i] = if self.last_output ^ self.is_inverting() {
                5.0
            } else {
                0.0
            };
            i0 += 1;
        }
        self.hs2 = self.gwidth * (self.input_count as i32 / 2 + 1);
        self.set_bbox_pts(self.base.point1, self.base.point2, self.hs2 as f64);
        if self.has_schmitt_inputs() {
            self.schmitt_poly = Some(self.schmitt_polygon(self.gsize as f64, 0.47));
        }
        self.build_poly();
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n1: usize) -> bool {
        n1 == self.input_count
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == self.input_count {
            return self.base.current;
        }
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        let n = self.base.nodes[self.input_count];
        st.stamp_voltage_source_dynamic(0, n, self.base.volt_source as usize);
    }

    fn do_step(&mut self, st: &mut State) {
        let mut f = self.calc_function();
        if self.is_inverting() {
            f = !f;
        }
        // Detect oscillation, using the same strategy as Atanua.
        if self.last_output == !f {
            self.oscillation_count += 1;
            if self.oscillation_count > 50 {
                self.oscillation_count = 0;
                if st.getrand(10) > 5 {
                    f = self.last_output;
                }
            }
        } else {
            self.oscillation_count = 0;
        }
        self.last_output = f;
        let res = if f { self.high_voltage } else { 0.0 };
        let n = self.base.nodes[self.input_count];
        st.update_voltage_source(0, n, self.base.volt_source as usize, res);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = self.gate.gate_name().to_string();
        arr[1] = format!(
            "Vout = {}",
            units::get_voltage_text(self.base.volts[self.input_count])
        );
        arr[2] = format!("Iout = {}", units::get_current_text(self.get_current()));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (lead2, point2) = (self.base.lead2, self.base.point2);
        for i in 0..self.input_count {
            let c = ctx.voltage_color(self.base.volts[i], self.needs_highlight(ctx));
            d.set_color(&c);
            draw_thick_line(d, self.in_posts[i], self.in_gates[i]);
        }
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base.volts[self.input_count], hl);
        d.set_color(&c);
        draw_thick_line(d, lead2, point2);
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        crate::elm::draw_thick_open_polygon(d, &self.gate_poly.xpoints, &self.gate_poly.ypoints);
        if ctx.s.euro_gates {
            let center = interp_point(self.base.point1, self.base.point2, 0.5);
            let (size, bold) = ctx.s.units_font;
            d.set_font(size, bold);
            d.set_text_align_center();
            d.set_text_baseline_middle();
            d.draw_string(self.gate.gate_text(), center.x, center.y - 6 * self.gsize);
            d.set_text_align_start();
            d.set_text_baseline_alphabetic();
        }
        if let Some(sp) = &self.schmitt_poly {
            d.set_line_width(2.0);
            crate::elm::draw_open_polygon(d, &sp.xpoints, &sp.ypoints);
            d.set_line_width(1.0);
        }
        if let Some(lp) = &self.line_points {
            for i in 0..lp.len().saturating_sub(1) {
                draw_thick_line(d, lp[i], lp[i + 1]);
            }
        }
        if self.is_inverting() {
            draw_thick_circle(d, self.pcircle.x as f64, self.pcircle.y as f64, 3.0);
        }
        let cur = self.base.current;
        let b = &mut self.base;
        b.curcount = crate::elm::dot_count_add(cur, b.curcount, ctx.s);
        let cc = self.base.curcount;
        self.draw_dots_range(d, ctx, lead2, point2, cc);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(
                crate::elm::EditInfo::text("# of Inputs", self.input_count as f64)
                    .with_dimensionless(true),
            ),
            1 => Some(crate::elm::EditInfo::text(
                "High Voltage (V)",
                self.high_voltage,
            )),
            2 => Some(crate::elm::EditInfo::checkbox(
                "Schmitt Inputs",
                0.0,
                self.has_schmitt_inputs(),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 && ei.value >= 1.0 {
            self.input_count = ei.value as usize;
            self.set_points();
        }
        if n == 1 {
            self.high_voltage = ei.value;
            last_high_voltage_set(ei.value);
        }
        if n == 2 {
            if ei.checked() {
                self.base.flags |= GATE_FLAG_SCHMITT;
            } else {
                self.base.flags &= !GATE_FLAG_SCHMITT;
            }
            self.set_points();
        }
    }
}

impl GateElm {
    /// `AndGateElm.setPoints` / `OrGateElm.setPoints` polygon construction.
    fn build_poly(&mut self) {
        match self.gate {
            GateKind::And | GateKind::Nand => {
                let mut poly = crate::geom::Polygon::new();
                let (tl, bl) =
                    interp_point2(self.base.lead1, self.base.lead2, 0.0, self.hs2 as f64);
                poly.add_point(tl.x, tl.y);
                for i in 0..10 {
                    let a = i as f64 * 0.1;
                    let b = (1.0 - a * a).sqrt();
                    let (pt, _pb) = interp_point2(
                        self.base.lead1,
                        self.base.lead2,
                        0.5 + a / 2.0,
                        b * self.hs2 as f64,
                    );
                    poly.add_point(pt.x, pt.y);
                }
                poly.add_point(self.base.lead2.x, self.base.lead2.y);
                for i in (0..10).rev() {
                    let a = i as f64 * 0.1;
                    let b = (1.0 - a * a).sqrt();
                    let (_pt, pb) = interp_point2(
                        self.base.lead1,
                        self.base.lead2,
                        0.5 + a / 2.0,
                        b * self.hs2 as f64,
                    );
                    poly.add_point(pb.x, pb.y);
                }
                poly.add_point(bl.x, bl.y);
                self.gate_poly = poly;
            }
            _ => {
                let mut poly = crate::geom::Polygon::new();
                let dn = self.base.dn;
                let mut line_points: Option<Vec<Point>> = None;
                if self.gate == GateKind::Xor {
                    line_points = Some(Vec::with_capacity(5));
                }
                let (p0, p1) = (self.base.lead1, self.base.lead2);
                for i in 0..16 {
                    let a = i as f64 / 16.0;
                    let b = 1.0 - a * a;
                    let (pt, _pb) = interp_point2(p0, p1, 0.5 + a / 2.0, b * self.hs2 as f64);
                    poly.add_point(pt.x, pt.y);
                }
                poly.add_point(self.base.lead2.x, self.base.lead2.y);
                for i in (0..16).rev() {
                    let a = i as f64 / 16.0;
                    let b = 1.0 - a * a;
                    let (_pt, pb) = interp_point2(p0, p1, 0.5 + a / 2.0, b * self.hs2 as f64);
                    poly.add_point(pb.x, pb.y);
                }
                let ww2 = if self.ww == 0 {
                    dn * 2.0
                } else {
                    self.ww as f64 * 2.0
                };
                for i in 0..5 {
                    let a = (i as f64 - 2.0) / 2.0;
                    let b = 4.0 * (1.0 - a * a) - 2.0;
                    let pt = crate::geom::interp_point_offset(p0, p1, b / ww2, a * self.hs2 as f64);
                    poly.add_point(pt.x, pt.y);
                    if let Some(lp) = line_points.as_mut() {
                        lp.push(crate::geom::interp_point_offset(
                            p0,
                            p1,
                            (b - 5.0) / ww2,
                            a * self.hs2 as f64,
                        ));
                    }
                }
                self.gate_poly = poly;
                self.line_points = line_points;
            }
        }
        if self.is_inverting() {
            let dn = self.base.dn;
            self.pcircle = interp_point(
                self.base.point1,
                self.base.point2,
                0.5 + (self.ww + 4) as f64 / dn,
            );
            self.base.lead2 = interp_point(
                self.base.point1,
                self.base.point2,
                0.5 + (self.ww + 8) as f64 / dn,
            );
        }
    }
}

/// `InverterElm` — note that it extends `CircuitElm` directly, not `GateElm`.
pub struct InverterElm {
    pub base: crate::elm::Base,
    pub slew_rate: f64,
    pub high_voltage: f64,
    pub last_output_voltage: f64,
    pub gate_poly: crate::geom::Polygon,
    pub pcircle: Point,
}

impl InverterElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = InverterElm {
            base: crate::elm::Base::at(x, y),
            slew_rate: 0.5,
            high_voltage: last_high_voltage_get(),
            last_output_voltage: 0.0,
            gate_poly: crate::geom::Polygon::new(),
            pcircle: Point::new(0, 0),
        };
        e.base.no_diagonal = true;
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let slew_rate = toks.next_f64().unwrap_or(0.5);
        let high_voltage = toks.next_f64().unwrap_or(5.0);
        let mut e = InverterElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            slew_rate,
            high_voltage,
            last_output_voltage: 0.0,
            gate_poly: crate::geom::Polygon::new(),
            pcircle: Point::new(0, 0),
        };
        e.base.no_diagonal = true;
        e
    }
}

impl Elm for InverterElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Inverter
    }
    fn dump_type(&self) -> i32 {
        'I' as i32
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.dump_base(),
            self.slew_rate,
            self.high_voltage
        )
    }

    fn set_points(&mut self) {
        self.base_set_points();
        let dn = self.base.dn;
        let hs = 16.0;
        let mut ww = 16.0;
        if ww > dn / 2.0 {
            ww = dn / 2.0;
        }
        self.base.lead1 = interp_point(self.base.point1, self.base.point2, 0.5 - ww / dn);
        self.base.lead2 = interp_point(self.base.point1, self.base.point2, 0.5 + (ww + 2.0) / dn);
        self.pcircle = interp_point(self.base.point1, self.base.point2, 0.5 + (ww - 2.0) / dn);
        let mut poly = crate::geom::Polygon::new();
        let (a, b) = interp_point2(self.base.lead1, self.base.lead2, 0.0, hs);
        let c = interp_point(self.base.point1, self.base.point2, 0.5 + (ww - 5.0) / dn);
        poly.add_point(a.x, a.y);
        poly.add_point(b.x, b.y);
        poly.add_point(c.x, c.y);
        self.gate_poly = poly;
        self.set_bbox_pts(self.base.point1, self.base.point2, hs);
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn stamp(&mut self, st: &mut State) {
        let n = self.base.nodes[1];
        st.stamp_voltage_source_dynamic(0, n, self.base.volt_source as usize);
    }

    fn start_iteration(&mut self, _st: &mut State) {
        self.last_output_voltage = self.base.volts[1];
    }

    fn do_step(&mut self, st: &mut State) {
        let out = if self.base.volts[0] > self.high_voltage * 0.5 {
            0.0
        } else {
            self.high_voltage
        };
        let max_step = self.slew_rate * st.time_step * 1e9;
        let out = (self.last_output_voltage + max_step)
            .min(out)
            .max(self.last_output_voltage - max_step);
        let n = self.base.nodes[1];
        st.update_voltage_source(0, n, self.base.volt_source as usize, out);
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n1: usize) -> bool {
        n1 == 1
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 1 {
            return self.base.current;
        }
        0.0
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "inverter".to_string();
        arr[1] = format!("Vi = {}", units::get_voltage_text(self.base.volts[0]));
        arr[2] = format!("Vo = {}", units::get_voltage_text(self.base.volts[1]));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.draw_posts(d, ctx);
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        crate::elm::draw_thick_open_polygon(d, &self.gate_poly.xpoints, &self.gate_poly.ypoints);
        if ctx.s.euro_gates {
            let center = interp_point(self.base.point1, self.base.point2, 0.5);
            let (size, bold) = ctx.s.units_font;
            d.set_font(size, bold);
            d.set_text_align_center();
            d.set_text_baseline_middle();
            d.draw_string("1", center.x, center.y - 6);
            d.set_text_align_start();
            d.set_text_baseline_alphabetic();
        }
        draw_thick_circle(d, self.pcircle.x as f64, self.pcircle.y as f64, 3.0);
        let cur = self.base.current;
        let b = &mut self.base;
        b.curcount = crate::elm::dot_count_add(cur, b.curcount, ctx.s);
        let cc = self.base.curcount;
        let (lead2, point2) = (self.base.lead2, self.base.point2);
        self.draw_dots_range(d, ctx, lead2, point2, cc);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                "Slew Rate (V/ns)",
                self.slew_rate,
            )),
            1 => Some(crate::elm::EditInfo::text(
                "High Voltage (V)",
                self.high_voltage,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            self.slew_rate = ei.value;
        }
        if n == 1 {
            self.high_voltage = ei.value;
            last_high_voltage_set(ei.value);
        }
    }

    fn shortcut(&self) -> char {
        '1'
    }
}

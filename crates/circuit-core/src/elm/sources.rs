// SPDX-License-Identifier: GPL-2.0-or-later
//! Voltage and current sources — a port of CircuitJS1's `VoltageElm`,
//! `RailElm`, `NoiseElm`, `SquareRailElm`, `VarRailElm`, `ClockElm` and
//! `CurrentElm` (Copyright (C) Paul Falstad and Iain Sharp).

use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{draw_thick_circle, draw_thick_line, Elm, ElmKind};
use crate::geom::{interp_point, interp_point2, Point};
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

/// Waveform selector values, from `VoltageElm`.
pub const WF_DC: i32 = 0;
pub const WF_AC: i32 = 1;
pub const WF_SQUARE: i32 = 2;
pub const WF_TRIANGLE: i32 = 3;
pub const WF_SAWTOOTH: i32 = 4;
pub const WF_PULSE: i32 = 5;
pub const WF_NOISE: i32 = 6;
pub const WF_VAR: i32 = 7;

const FLAG_COS: i32 = 2;
const FLAG_PULSE_DUTY: i32 = 4;

/// The original divided by the literal `1.41421356` rather than `sqrt(2)`;
/// the display difference is in the ninth significant digit.
#[allow(clippy::approx_constant)]
const RMS_FACTOR: f64 = 1.41421356;

/// The pulse duty cycle used before it became configurable.
pub const DEFAULT_PULSE_DUTY: f64 = 1.0 / (2.0 * std::f64::consts::PI);

/// `VoltageElm`.
pub struct VoltageElm {
    pub base: crate::elm::Base,
    pub waveform: i32,
    pub frequency: f64,
    pub max_voltage: f64,
    pub freq_time_zero: f64,
    pub bias: f64,
    pub phase_shift: f64,
    pub duty_cycle: f64,
    pub noise_value: f64,
    /// `RailElm.FLAG_CLOCK`.
    pub clock: bool,
    /// Slider position for `VarRailElm` (0..100).
    pub var_position: i32,
    pub slider_text: String,
}

/// `VoltageElm.circleSize`.
pub const CIRCLE_SIZE: f64 = 17.0;

impl VoltageElm {
    pub fn new(x: i32, y: i32, wf: i32) -> Self {
        let mut e = VoltageElm {
            base: crate::elm::Base::at(x, y),
            waveform: wf,
            frequency: 40.0,
            max_voltage: 5.0,
            freq_time_zero: 0.0,
            bias: 0.0,
            phase_shift: 0.0,
            duty_cycle: 0.5,
            noise_value: 0.0,
            clock: false,
            var_position: 0,
            slider_text: String::new(),
        };
        e.reset();
        e
    }

    /// Port of the `VoltageElm(xa, ya, xb, yb, f, st)` constructor.
    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = VoltageElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            waveform: WF_DC,
            frequency: 40.0,
            max_voltage: 5.0,
            freq_time_zero: 0.0,
            bias: 0.0,
            phase_shift: 0.0,
            duty_cycle: 0.5,
            noise_value: 0.0,
            clock: false,
            var_position: 0,
            slider_text: String::new(),
        };
        // Each field is read independently, as the Java constructor does: its
        // six `st.nextToken()` calls sit in one `try` block, so a short line
        // throws part-way through but every assignment already made stands.
        // The port's all-or-nothing form (`if let (Some(..), ..) = (..)`)
        // discarded the whole group when a single token was missing, and most
        // of the corpus writes the short form: `v ... 0 0 40.0 10.0 0.0` left
        // `maxVoltage` at the default 5 instead of 10.
        e.waveform = toks.next_i32().unwrap_or(e.waveform);
        e.frequency = toks.next_f64().unwrap_or(e.frequency);
        e.max_voltage = toks.next_f64().unwrap_or(e.max_voltage);
        e.bias = toks.next_f64().unwrap_or(e.bias);
        e.phase_shift = toks.next_f64().unwrap_or(e.phase_shift);
        e.duty_cycle = toks.next_f64().unwrap_or(e.duty_cycle);
        if e.base.flags & FLAG_COS != 0 {
            e.base.flags &= !FLAG_COS;
            e.phase_shift = std::f64::consts::PI / 2.0;
        }
        // Old circuit files have the wrong duty cycle for pulse waveforms
        // (it wasn't configurable in the past).
        if e.base.flags & FLAG_PULSE_DUTY == 0 && e.waveform == WF_PULSE {
            e.duty_cycle = DEFAULT_PULSE_DUTY;
        }
        e.reset();
        e
    }

    pub fn reset(&mut self) {
        self.freq_time_zero = 0.0;
        self.base.curcount = 0.0;
    }

    /// The body of `dump`, parameterised by the subclass's `getDumpType` —
    /// `RailElm`, `ClockElm`, `VarRailElm` and `NoiseElm` all inherit this
    /// serialisation but write their own type code.
    pub fn dump_with_type(&self, t: i32) -> String {
        let ts = if t < 127 {
            ((t as u8) as char).to_string()
        } else {
            t.to_string()
        };
        // The flag records that the pulse duty cycle is meaningful.
        let b = &self.base;
        let flags = if self.waveform == WF_PULSE {
            b.flags | FLAG_PULSE_DUTY
        } else {
            b.flags & !FLAG_PULSE_DUTY
        };
        format!(
            "{ts} {} {} {} {} {} {} {} {} {} {} {}",
            b.x,
            b.y,
            b.x2,
            b.y2,
            flags,
            self.waveform,
            self.frequency,
            self.max_voltage,
            self.bias,
            self.phase_shift,
            self.duty_cycle
        )
    }

    fn triangle_func(x: f64) -> f64 {
        if x < std::f64::consts::PI {
            x * (2.0 / std::f64::consts::PI) - 1.0
        } else {
            1.0 - (x - std::f64::consts::PI) * (2.0 / std::f64::consts::PI)
        }
    }

    /// `VoltageElm.getVoltage()`.
    ///
    /// Takes `&mut self` because `VarRailElm` writes the slider value back
    /// into `frequency`, exactly as the original does.
    pub fn get_voltage(&mut self, st: &State) -> f64 {
        if self.waveform != WF_DC && st.dc_analysis {
            return self.bias;
        }
        let pi = std::f64::consts::PI;
        let w = 2.0 * pi * (st.t - self.freq_time_zero) * self.frequency + self.phase_shift;
        match self.waveform {
            WF_DC => self.max_voltage + self.bias,
            WF_AC => w.sin() * self.max_voltage + self.bias,
            WF_SQUARE => {
                if w % (2.0 * pi) > 2.0 * pi * self.duty_cycle {
                    self.bias - self.max_voltage
                } else {
                    self.bias + self.max_voltage
                }
            }
            WF_TRIANGLE => self.bias + Self::triangle_func(w % (2.0 * pi)) * self.max_voltage,
            WF_SAWTOOTH => {
                self.bias + (w % (2.0 * pi)) * (self.max_voltage / pi) - self.max_voltage
            }
            WF_PULSE => {
                if w % (2.0 * pi) < 2.0 * pi * self.duty_cycle {
                    self.max_voltage + self.bias
                } else {
                    self.bias
                }
            }
            WF_NOISE => self.noise_value,
            _ => 0.0,
        }
    }

    pub fn get_scope_waveform_name(&self) -> &'static str {
        match self.waveform {
            WF_DC | WF_VAR => "voltage source",
            WF_AC => "A/C source",
            WF_SQUARE => "square wave gen",
            WF_PULSE => "pulse gen",
            WF_SAWTOOTH => "sawtooth gen",
            WF_TRIANGLE => "triangle gen",
            WF_NOISE => "noise gen",
            _ => "source",
        }
    }

    /// `VoltageElm.getInfo`, parameterised by the subclass's virtual
    /// `getVoltageDiff()` and by whether the element is a one-post rail.
    ///
    /// The Java method asked `this instanceof RailElm` and `getVoltageDiff()`,
    /// both of which dispatch virtually: a `RailElm` reads `volts[0]` and
    /// labels the reading `V`, while a two-post source reads `volts[1] -
    /// volts[0]` and labels it `Vd`. Rust cannot dispatch through the inner
    /// `VoltageElm` a rail holds, so the two values are passed in.
    pub fn get_info_with(&self, arr: &mut [String], voltage_diff: f64, is_rail: bool) {
        arr[0] = self.get_scope_waveform_name().to_string();
        arr[1] = format!("I = {}", units::get_current_text(self.base.current));
        arr[2] = format!(
            "{} = {}",
            if is_rail { "V" } else { "Vd" },
            units::get_voltage_text(voltage_diff)
        );
        let mut i = 3;
        if self.waveform != WF_DC && self.waveform != WF_VAR && self.waveform != WF_NOISE {
            arr[i] = format!("f = {}", units::get_unit_text(self.frequency, "Hz"));
            i += 1;
            arr[i] = format!("Vmax = {}", units::get_voltage_text(self.max_voltage));
            i += 1;
            if self.waveform == WF_AC && self.bias == 0.0 {
                arr[i] = format!(
                    "V(rms) = {}",
                    units::get_voltage_text(self.max_voltage / RMS_FACTOR)
                );
                i += 1;
            }
            if self.bias != 0.0 {
                arr[i] = format!("Voff = {}", units::get_voltage_text(self.bias));
            } else if self.frequency > 500.0 {
                arr[i] = format!(
                    "wavelength = {}",
                    units::get_unit_text(2.9979e8 / self.frequency, "m")
                );
            }
            i += 1;
        }
        let _ = i;
    }
}

impl Elm for VoltageElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Voltage
    }
    fn dump_type(&self) -> i32 {
        'v' as i32
    }

    fn dump(&self) -> String {
        self.dump_with_type(self.dump_type())
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(if self.waveform == WF_DC || self.waveform == WF_VAR {
            8
        } else {
            (CIRCLE_SIZE * 2.0) as i32
        });
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        let vs = self.base.volt_source as usize;
        if self.waveform == WF_DC {
            let v = self.get_voltage(st);
            st.stamp_voltage_source(n0, n1, vs, v);
        } else {
            st.stamp_voltage_source_dynamic(n0, n1, vs);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        if self.waveform != WF_DC {
            let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
            let vs = self.base.volt_source as usize;
            let v = self.get_voltage(st);
            st.update_voltage_source(n0, n1, vs, v);
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        if self.waveform == WF_NOISE {
            self.noise_value = (st.rand.next_double() * 2.0 - 1.0) * self.max_voltage + self.bias;
        }
    }

    fn get_voltage_diff(&self) -> f64 {
        // Two-post form. A `RailElm` overrides this with `volts[0]`; anything
        // that reaches this method on a one-post element through a nested
        // `VoltageElm` (the shared draw / info helpers below) passes its own
        // value instead, because Rust has no virtual dispatch through a field.
        self.base.volts[1] - self.base.volts[0]
    }

    fn get_power(&self) -> f64 {
        -self.get_voltage_diff() * self.base.current
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        self.get_info_with(arr, self.get_voltage_diff(), false);
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.set_bbox(self.base.x, self.base.y, self.base.x2, self.base.y2);
        self.draw2leads(d, ctx);
        let (lead1, lead2) = (self.base.lead1, self.base.lead2);
        let hl = self.needs_highlight(ctx);
        if self.waveform == WF_DC {
            let c = ctx.voltage_color(self.base.volts[0], hl);
            d.set_color(&c);
            if let Some(c) = ctx.power_color(self.get_power(), hl) {
                d.set_color(&c);
            }
            let (ps1, ps2) = interp_point2(lead1, lead2, 0.0, 10.0);
            draw_thick_line(d, ps1, ps2);
            let c = ctx.voltage_color(self.base.volts[1], hl);
            d.set_color(&c);
            if let Some(c) = ctx.power_color(self.get_power(), hl) {
                d.set_color(&c);
            }
            let (ps1, ps2) = interp_point2(lead1, lead2, 1.0, 16.0);
            draw_thick_line(d, ps1, ps2);
            self.set_bbox_pts(self.base.point1, self.base.point2, 16.0);
        } else {
            let (point1, point2) = (self.base.point1, self.base.point2);
            self.set_bbox_pts(point1, point2, CIRCLE_SIZE);
            let ps1 = interp_point(lead1, lead2, 0.5);
            self.draw_waveform(d, ctx, ps1, self.get_power());
            let inds = if self.bias > 0.0 || (self.bias == 0.0 && self.waveform == WF_PULSE) {
                "+"
            } else {
                "*"
            };
            let white = ctx.s.white_color.clone();
            d.set_color(&white);
            let (size, bold) = ctx.s.units_font;
            d.set_font(size, bold);
            let dn = self.base.dn;
            let dsign = self.base.dsign as f64;
            let mut pp = crate::geom::interp_point_offset(
                point1,
                point2,
                (dn / 2.0 + CIRCLE_SIZE + 4.0) / dn,
                10.0 * dsign,
            );
            pp.y += 4;
            let w = ctx.measure(inds, size, bold);
            d.draw_string(inds, pp.x - (w / 2.0) as i32, pp.y);
        }
        let cc = self.update_dot_count(ctx);
        if !ctx.is_dragging() {
            if self.waveform == WF_DC {
                let (point1, point2) = (self.base.point1, self.base.point2);
                self.draw_dots_range(d, ctx, point1, point2, cc);
            } else {
                let (point1, point2) = (self.base.point1, self.base.point2);
                self.draw_dots_range(d, ctx, point1, lead1, cc);
                self.draw_dots_range(d, ctx, point2, lead2, -cc);
            }
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text(
                if self.waveform == WF_DC {
                    "Voltage"
                } else {
                    "Max Voltage"
                },
                self.max_voltage,
            )),
            1 => Some(crate::elm::EditInfo::choice(
                "Waveform",
                vec![
                    "D/C".to_string(),
                    "A/C".to_string(),
                    "Square Wave".to_string(),
                    "Triangle".to_string(),
                    "Sawtooth".to_string(),
                    "Pulse".to_string(),
                    "Noise".to_string(),
                ],
                self.waveform,
            )),
            2 => Some(crate::elm::EditInfo::text("DC Offset (V)", self.bias)),
            _ => {
                if self.waveform == WF_DC || self.waveform == WF_NOISE {
                    return None;
                }
                match n {
                    3 => Some(crate::elm::EditInfo::text("Frequency (Hz)", self.frequency)),
                    4 => Some(
                        crate::elm::EditInfo::text(
                            "Phase Offset (degrees)",
                            self.phase_shift * 180.0 / std::f64::consts::PI,
                        )
                        .with_dimensionless(true),
                    ),
                    5 if self.waveform == WF_PULSE || self.waveform == WF_SQUARE => Some(
                        crate::elm::EditInfo::text("Duty Cycle", self.duty_cycle * 100.0)
                            .with_dimensionless(true),
                    ),
                    _ => None,
                }
            }
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        if n == 0 {
            self.max_voltage = ei.value;
        }
        if n == 2 {
            self.bias = ei.value;
        }
        if n == 3 {
            // Adjust time zero to maintain continuity in the waveform even
            // though the frequency has changed.
            let oldfreq = self.frequency;
            self.frequency = ei.value;
            self.freq_time_zero = st.t - oldfreq * (st.t - self.freq_time_zero) / self.frequency;
        }
        if n == 1 {
            let ow = self.waveform;
            self.waveform = ei.selected();
            if self.waveform == WF_DC && ow != WF_DC {
                self.bias = 0.0;
            }
            if self.waveform == WF_PULSE && ow != WF_PULSE {
                self.duty_cycle = DEFAULT_PULSE_DUTY;
            } else if ow == WF_PULSE && self.waveform != WF_PULSE {
                self.duty_cycle = 0.5;
            }
            self.set_points();
        }
        if n == 4 {
            self.phase_shift = ei.value * std::f64::consts::PI / 180.0;
        }
        if n == 5 {
            self.duty_cycle = ei.value * 0.01;
        }
    }
}

impl VoltageElm {
    /// `VoltageElm.drawWaveform`.
    ///
    /// `power` is the caller's virtual `getPower()`. A `RailElm` draws its
    /// circular waveform through this helper but derives its power from
    /// `volts[0]` (one post), so it must not let the helper recompute it from
    /// `volts[1]` — that read is what made every non-DC rail panic in the
    /// renderer (`index out of bounds: the len is 1 but the index is 1`).
    fn draw_waveform(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx, center: Point, power: f64) {
        let hl = self.needs_highlight(ctx);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            crate::color::Color::GRAY
        };
        d.set_color(&col);
        if let Some(c) = ctx.power_color(power, hl) {
            d.set_color(&c);
        }
        let (xc, mut yc) = (center.x, center.y);
        if self.waveform != WF_NOISE {
            draw_thick_circle(d, xc as f64, yc as f64, CIRCLE_SIZE);
        }
        let wl = 8;
        self.adjust_bbox(
            xc - CIRCLE_SIZE as i32,
            yc - CIRCLE_SIZE as i32,
            xc + CIRCLE_SIZE as i32,
            yc + CIRCLE_SIZE as i32,
        );
        match self.waveform {
            WF_DC => {}
            WF_SQUARE => {
                let mut xc2 = (wl as f64 * 2.0 * self.duty_cycle - wl as f64 + xc as f64) as i32;
                xc2 = xc2.clamp(xc - wl + 3, xc + wl - 3);
                draw_thick_line(d, Point::new(xc - wl, yc - wl), Point::new(xc - wl, yc));
                draw_thick_line(d, Point::new(xc - wl, yc - wl), Point::new(xc2, yc - wl));
                draw_thick_line(d, Point::new(xc2, yc - wl), Point::new(xc2, yc + wl));
                draw_thick_line(d, Point::new(xc + wl, yc + wl), Point::new(xc2, yc + wl));
                draw_thick_line(d, Point::new(xc + wl, yc), Point::new(xc + wl, yc + wl));
            }
            WF_PULSE => {
                yc += wl / 2;
                draw_thick_line(d, Point::new(xc - wl, yc - wl), Point::new(xc - wl, yc));
                draw_thick_line(
                    d,
                    Point::new(xc - wl, yc - wl),
                    Point::new(xc - wl / 2, yc - wl),
                );
                draw_thick_line(
                    d,
                    Point::new(xc - wl / 2, yc - wl),
                    Point::new(xc - wl / 2, yc),
                );
                draw_thick_line(d, Point::new(xc - wl / 2, yc), Point::new(xc + wl, yc));
            }
            WF_SAWTOOTH => {
                draw_thick_line(d, Point::new(xc, yc - wl), Point::new(xc - wl, yc));
                draw_thick_line(d, Point::new(xc, yc - wl), Point::new(xc, yc + wl));
                draw_thick_line(d, Point::new(xc, yc + wl), Point::new(xc + wl, yc));
            }
            WF_TRIANGLE => {
                let xl = 5;
                draw_thick_line(d, Point::new(xc - xl * 2, yc), Point::new(xc - xl, yc - wl));
                draw_thick_line(d, Point::new(xc - xl, yc - wl), Point::new(xc, yc));
                draw_thick_line(d, Point::new(xc, yc), Point::new(xc + xl, yc + wl));
                draw_thick_line(d, Point::new(xc + xl, yc + wl), Point::new(xc + xl * 2, yc));
            }
            WF_NOISE => {
                let col = if hl {
                    ctx.s.select_color.clone()
                } else {
                    ctx.s.white_color.clone()
                };
                d.set_color(&col);
                let (size, bold) = ctx.s.units_font;
                d.set_font(size, bold);
                d.set_text_align_center();
                d.set_text_baseline_middle();
                d.draw_string("Noise", xc, yc);
                d.set_text_align_start();
                d.set_text_baseline_alphabetic();
            }
            WF_AC => {
                let xl = 10;
                d.set_line_width(3.0);
                let pi = std::f64::consts::PI;
                let mut prev: Option<Point> = None;
                for i in -xl..=xl {
                    let yy = yc + (0.95 * ((i as f64) * pi / xl as f64).sin() * wl as f64) as i32;
                    let p = Point::new(xc + i, yy);
                    if let Some(q) = prev {
                        d.draw_line(q.x, q.y, p.x, p.y);
                    }
                    prev = Some(p);
                }
                d.set_line_width(1.0);
            }
            _ => {}
        }
        if ctx.s.show_values && self.waveform != WF_NOISE {
            let s = units::get_short_unit_text(self.frequency, "Hz");
            if self.base.dx == 0 || self.base.dy == 0 {
                self.draw_values(d, ctx, &s, CIRCLE_SIZE);
            }
        }
    }
}

/// `RailElm` — a one-post voltage source.
pub struct RailElm {
    pub v: VoltageElm,
}

impl RailElm {
    pub fn new(x: i32, y: i32, wf: i32) -> Self {
        RailElm {
            v: VoltageElm::new(x, y, wf),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        RailElm {
            v: VoltageElm::undump(x1, y1, x2, y2, f, toks),
        }
    }

    fn rail_text(&self) -> Option<String> {
        None
    }
}

impl Elm for RailElm {
    fn base(&self) -> &crate::elm::Base {
        &self.v.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.v.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Rail
    }
    fn dump_type(&self) -> i32 {
        'R' as i32
    }

    fn dump(&self) -> String {
        self.v.dump_with_type(self.dump_type())
    }

    fn post_count(&self) -> usize {
        1
    }

    fn set_points(&mut self) {
        self.v.set_points();
        let dn = self.v.base.dn;
        self.v.base.lead1 = interp_point(
            self.v.base.point1,
            self.v.base.point2,
            1.0 - CIRCLE_SIZE / dn,
        );
    }

    fn has_ground_connection(&self, _n1: usize) -> bool {
        true
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn stamp(&mut self, st: &mut State) {
        let n0 = self.v.base.nodes[0];
        let vs = self.v.base.volt_source as usize;
        if self.v.waveform == WF_DC {
            let v = self.v.get_voltage(st);
            st.stamp_voltage_source(0, n0, vs, v);
        } else {
            st.stamp_voltage_source_dynamic(0, n0, vs);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        if self.v.waveform != WF_DC {
            let n0 = self.v.base.nodes[0];
            let vs = self.v.base.volt_source as usize;
            let v = self.v.get_voltage(st);
            st.update_voltage_source(0, n0, vs, v);
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        self.v.step_finished(st);
    }

    fn get_voltage_diff(&self) -> f64 {
        self.v.base.volts[0]
    }

    fn get_power(&self) -> f64 {
        -self.get_voltage_diff() * self.v.base.current
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        // The inherited `getInfo` reads the virtual `getVoltageDiff()` and
        // asks `instanceof RailElm`; for a rail that means `volts[0]` and the
        // `V` label. Passing them in keeps the panic-prone `volts[1]` read out
        // of the one-post path.
        self.v.get_info_with(arr, self.v.base.volts[0], true);
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let rt = self.rail_text();
        let (size, bold) = ctx.s.units_font;
        let mut w = if let Some(t) = &rt {
            ctx.measure(t, size, bold) / 2.0
        } else {
            CIRCLE_SIZE
        };
        let dn = self.v.base.dn;
        if w > dn * 0.8 {
            w = dn * 0.8;
        }
        let (point1, point2) = (self.v.base.point1, self.v.base.point2);
        self.v.base.lead1 = interp_point(point1, point2, 1.0 - w / dn);
        let lead1 = self.v.base.lead1;
        self.set_bbox_pts(point1, point2, CIRCLE_SIZE);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.v.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);

        // drawRail
        if self.v.waveform == WF_SQUARE && self.v.clock {
            let col = if hl {
                ctx.s.select_color.clone()
            } else {
                ctx.s.white_color.clone()
            };
            d.set_color(&col);
            let (size, bold) = ctx.s.units_font;
            d.set_font(size, bold);
            d.set_text_align_center();
            d.set_text_baseline_middle();
            d.draw_string("CLK", self.v.base.x2, self.v.base.y2);
            d.set_text_align_start();
            d.set_text_baseline_alphabetic();
        } else if self.v.waveform == WF_DC || self.v.waveform == WF_VAR {
            let col = if hl {
                ctx.s.select_color.clone()
            } else {
                ctx.s.white_color.clone()
            };
            d.set_color(&col);
            if let Some(c) = ctx.power_color(self.get_power(), hl) {
                d.set_color(&c);
            }
            let v = if self.v.waveform == WF_VAR {
                self.v.frequency
            } else {
                self.v.max_voltage + self.v.bias
            };
            let mut s = if v.abs() < 1.0 {
                format!("{} V", units::show_format(v))
            } else {
                units::get_short_unit_text(v, "V")
            };
            if v > 0.0 {
                s = format!("+{s}");
            }
            let (size, bold) = ctx.s.units_font;
            d.set_font(size, bold);
            d.set_text_align_center();
            d.set_text_baseline_middle();
            d.draw_string(&s, self.v.base.x2, self.v.base.y2);
            d.set_text_align_start();
            d.set_text_baseline_alphabetic();
        } else {
            let point2 = self.v.base.point2;
            self.v.draw_waveform(d, ctx, point2, self.get_power());
        }

        self.draw_posts(d, ctx);
        let cur = self.v.base.current;
        let b = &mut self.v.base;
        b.curcount = crate::elm::dot_count_add(-cur, b.curcount, ctx.s);
        let cc = self.v.base.curcount;
        if !ctx.is_dragging() {
            self.draw_dots_range(d, ctx, point1, lead1, cc);
        }
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        self.v.edit_info(n)
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        self.v.set_edit_value(n, ei, st);
    }

    fn shortcut(&self) -> char {
        'V'
    }
}

/// `ClockElm` — a square rail with CLK caption.
pub struct ClockElm {
    pub r: RailElm,
}

impl ClockElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut r = RailElm::new(x, y, WF_SQUARE);
        r.v.max_voltage = 2.5;
        r.v.bias = 2.5;
        r.v.frequency = 100.0;
        r.v.clock = true;
        ClockElm { r }
    }
}

impl Elm for ClockElm {
    fn base(&self) -> &crate::elm::Base {
        &self.r.v.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.r.v.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Clock
    }
    fn dump_type(&self) -> i32 {
        'R' as i32
    }
    fn dump(&self) -> String {
        self.r.v.dump_with_type(self.dump_type())
    }
    fn post_count(&self) -> usize {
        1
    }
    fn set_points(&mut self) {
        self.r.set_points();
    }
    fn has_ground_connection(&self, _n1: usize) -> bool {
        true
    }
    fn voltage_source_count(&self) -> usize {
        1
    }
    fn stamp(&mut self, st: &mut State) {
        self.r.stamp(st);
    }
    fn do_step(&mut self, st: &mut State) {
        self.r.do_step(st);
    }
    fn step_finished(&mut self, st: &mut State) {
        self.r.step_finished(st);
    }
    fn get_voltage_diff(&self) -> f64 {
        self.r.get_voltage_diff()
    }
    fn get_power(&self) -> f64 {
        self.r.get_power()
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        self.r.get_info(arr);
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.r.draw(d, ctx);
    }
    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        self.r.edit_info(n)
    }
    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        self.r.set_edit_value(n, ei, st);
    }
    fn shortcut(&self) -> char {
        '\0'
    }
}

/// `VarRailElm` — a rail whose voltage is set by a slider.
pub struct VarRailElm {
    pub r: RailElm,
}

impl VarRailElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut r = RailElm::new(x, y, WF_VAR);
        r.v.slider_text = "Voltage".to_string();
        r.v.frequency = r.v.max_voltage;
        // `createSlider` derives the initial position from `frequency`.
        let denom = r.v.max_voltage - r.v.bias;
        r.v.var_position = if denom != 0.0 {
            ((r.v.frequency - r.v.bias) * 100.0 / denom) as i32
        } else {
            100
        };
        VarRailElm { r }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let mut r = RailElm::undump(x1, y1, x2, y2, f, toks);
        let mut text = toks.next()?;
        while let Some(t) = toks.next() {
            text.push(' ');
            text.push_str(&t);
        }
        // `%2B` is how a literal plus is written in this field.
        let text = text.replace("%2b", "+").replace("%2B", "+");
        r.v.slider_text = text.clone();
        let denom = r.v.max_voltage - r.v.bias;
        r.v.var_position = if denom != 0.0 {
            ((r.v.frequency - r.v.bias) * 100.0 / denom) as i32
        } else {
            100
        };
        Some(VarRailElm { r })
    }

    /// The voltage the slider asks for; writes it back into `frequency` as the
    /// original's `getVoltage()` did.
    pub fn slider_voltage(&mut self) -> f64 {
        self.r.v.frequency = self.r.v.var_position as f64 * (self.r.v.max_voltage - self.r.v.bias)
            / 100.0
            + self.r.v.bias;
        self.r.v.frequency
    }
}

impl Elm for VarRailElm {
    fn base(&self) -> &crate::elm::Base {
        &self.r.v.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.r.v.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::VarRail
    }
    fn dump_type(&self) -> i32 {
        172
    }
    fn dump(&self) -> String {
        format!(
            "{} {}",
            self.r.v.dump_with_type(self.dump_type()),
            self.r.v.slider_text.replace('+', "%2B")
        )
    }
    fn post_count(&self) -> usize {
        1
    }
    fn set_points(&mut self) {
        self.r.set_points();
    }
    fn has_ground_connection(&self, _n1: usize) -> bool {
        true
    }
    fn voltage_source_count(&self) -> usize {
        1
    }
    fn stamp(&mut self, st: &mut State) {
        let v = self.slider_voltage();
        let n0 = self.r.v.base.nodes[0];
        let vs = self.r.v.base.volt_source as usize;
        st.stamp_voltage_source_dynamic(0, n0, vs);
        st.update_voltage_source(0, n0, vs, v);
    }
    fn do_step(&mut self, st: &mut State) {
        let v = self.slider_voltage();
        let n0 = self.r.v.base.nodes[0];
        let vs = self.r.v.base.volt_source as usize;
        st.update_voltage_source(0, n0, vs, v);
    }
    fn get_voltage_diff(&self) -> f64 {
        self.r.v.base.volts[0]
    }
    fn get_power(&self) -> f64 {
        // `VarRailElm extends RailElm extends VoltageElm`, so it inherits
        // `VoltageElm.getPower()` (negative), not `CircuitElm.getPower()`.
        // Leaving this to the trait default flipped the sign of the reported
        // power and of the power colouring.
        -self.get_voltage_diff() * self.r.v.base.current
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        self.r.get_info(arr);
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.r.draw(d, ctx);
    }
    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("Min Voltage", self.r.v.bias)),
            1 => Some(crate::elm::EditInfo::text(
                "Max Voltage",
                self.r.v.max_voltage,
            )),
            2 => {
                let mut ei = crate::elm::EditInfo::text("Slider Text", 0.0);
                ei.text = Some(self.r.v.slider_text.clone());
                Some(ei)
            }
            _ => None,
        }
    }
    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            self.r.v.bias = ei.value;
        }
        if n == 1 {
            self.r.v.max_voltage = ei.value;
        }
        if n == 2 {
            if let Some(t) = ei.text_value() {
                self.r.v.slider_text = t;
            }
        }
    }
    fn shortcut(&self) -> char {
        '\0'
    }
}

/// `CurrentElm`.
pub struct CurrentElm {
    pub base: crate::elm::Base,
    pub current_value: f64,
    pub broken: bool,
}

impl CurrentElm {
    pub fn new(x: i32, y: i32) -> Self {
        CurrentElm {
            base: crate::elm::Base::at(x, y),
            current_value: 0.01,
            broken: false,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        CurrentElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            current_value: toks.next_f64().unwrap_or(0.01),
            broken: false,
        }
    }
}

impl Elm for CurrentElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Current
    }
    fn dump_type(&self) -> i32 {
        'i' as i32
    }

    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.current_value)
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(26);
    }

    fn set_broken(&mut self, b: bool) {
        self.broken = b;
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        if self.broken {
            // No current path; stamping a current source would cause a matrix
            // error, so present a large resistance instead.
            st.stamp_resistor(n0, n1, 1e8);
            self.base.current = 0.0;
        } else {
            st.stamp_current_source(n0, n1, self.current_value);
            self.base.current = self.current_value;
        }
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[1] - self.base.volts[0]
    }

    fn get_power(&self) -> f64 {
        -self.get_voltage_diff() * self.base.current
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "current source".to_string();
        crate::elm::basic_info(self, arr);
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let cr = 12;
        self.draw2leads(d, ctx);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color((self.base.volts[0] + self.base.volts[1]) / 2.0, hl);
        d.set_color(&c);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (lead1, lead2) = (self.base.lead1, self.base.lead2);
        let center = interp_point(lead1, lead2, 0.5);
        draw_thick_circle(d, center.x as f64, center.y as f64, cr as f64);
        let ashaft1 = interp_point(lead1, lead2, 0.25);
        let ashaft2 = interp_point(lead1, lead2, 0.6);
        draw_thick_line(d, ashaft1, ashaft2);
        let p2 = interp_point(lead1, lead2, 0.75);
        let arrow = self.calc_arrow(center, p2, 4.0, 4.0);
        d.fill_polygon(&arrow.xpoints, &arrow.ypoints);
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox_pts(point1, point2, cr as f64);
        self.do_dots(d, ctx);
        if ctx.s.show_values && self.base.current != 0.0 {
            let s = units::get_short_unit_text(self.base.current, "A");
            if self.base.dx == 0 || self.base.dy == 0 {
                self.draw_values(d, ctx, &s, cr as f64);
            }
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n != 0 {
            return None;
        }
        Some(crate::elm::EditInfo::text(
            "Current (A)",
            self.current_value,
        ))
    }

    fn set_edit_value(&mut self, _n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        self.current_value = ei.value;
    }
}

// ===========================================================================
// Swept-frequency source
// ===========================================================================

/// `SweepElm.FLAG_LOG`.
pub const SWEEP_FLAG_LOG: i32 = 1;
/// `SweepElm.FLAG_BIDIR`.
pub const SWEEP_FLAG_BIDIR: i32 = 2;

/// `SweepElm.circleSize`.
const SWEEP_CIRCLE_SIZE: f64 = 17.0;

/// `SweepElm` — a sine source whose frequency sweeps between two limits.
///
/// The sweep increments are derived from [`State::time_step`], so the element
/// has to recompute them whenever the timestep changes. The original did that
/// in `reset()` and in `startIteration()`; `reset()` takes no state here, so
/// the parameters are left invalidated and computed on the first iteration.
/// The numerically observable result is the same because nothing reads
/// `fadd`/`fmul` before the first `start_iteration`.
pub struct SweepElm {
    pub base: crate::elm::Base,
    pub min_f: f64,
    pub max_f: f64,
    pub max_v: f64,
    pub sweep_time: f64,
    pub frequency: f64,
    pub fadd: f64,
    pub fmul: f64,
    pub freq_time: f64,
    pub saved_time_step: f64,
    pub dir: i32,
    /// Voltage held between `start_iteration` and `do_step`.
    pub v: f64,
}

impl SweepElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = SweepElm {
            base: crate::elm::Base::at(x, y),
            min_f: 20.0,
            max_f: 4000.0,
            max_v: 5.0,
            sweep_time: 0.1,
            frequency: 0.0,
            fadd: 0.0,
            fmul: 1.0,
            freq_time: 0.0,
            saved_time_step: -1.0,
            dir: 1,
            v: 0.0,
        };
        e.base.flags = SWEEP_FLAG_BIDIR;
        e.reset();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = SweepElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            min_f: toks.next_f64().unwrap_or(20.0),
            max_f: toks.next_f64().unwrap_or(4000.0),
            max_v: toks.next_f64().unwrap_or(5.0),
            sweep_time: toks.next_f64().unwrap_or(0.1),
            frequency: 0.0,
            fadd: 0.0,
            fmul: 1.0,
            freq_time: 0.0,
            saved_time_step: -1.0,
            dir: 1,
            v: 0.0,
        };
        e.reset();
        e
    }

    /// `SweepElm.setParams`. Takes the timestep rather than the whole [`State`]
    /// so `reset`-adjacent callers outside the loop can use it too.
    fn set_params(&mut self, time_step: f64) {
        if self.frequency < self.min_f || self.frequency > self.max_f {
            self.frequency = self.min_f;
            self.freq_time = 0.0;
            self.dir = 1;
        }
        if self.base.flags & SWEEP_FLAG_LOG == 0 {
            self.fadd = self.dir as f64 * time_step * (self.max_f - self.min_f) / self.sweep_time;
            self.fmul = 1.0;
        } else {
            self.fadd = 0.0;
            self.fmul =
                (self.max_f / self.min_f).powf(self.dir as f64 * time_step / self.sweep_time);
        }
        self.saved_time_step = time_step;
    }

    pub fn logarithmic(&self) -> bool {
        self.base.flags & SWEEP_FLAG_LOG != 0
    }

    pub fn bidirectional(&self) -> bool {
        self.base.flags & SWEEP_FLAG_BIDIR != 0
    }
}

impl Elm for SweepElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Sweep
    }
    fn dump_type(&self) -> i32 {
        170
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.dump_base(),
            self.min_f,
            self.max_f,
            self.max_v,
            self.sweep_time
        )
    }

    fn post_count(&self) -> usize {
        1
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn has_ground_connection(&self, _n1: usize) -> bool {
        true
    }

    fn set_points(&mut self) {
        self.base_set_points();
        if self.base.dn != 0.0 {
            self.base.lead1 = interp_point(
                self.base.point1,
                self.base.point2,
                1.0 - SWEEP_CIRCLE_SIZE / self.base.dn,
            );
        }
    }

    fn stamp(&mut self, st: &mut State) {
        // The value comes from `do_step`, so this is the dynamic form.
        let n0 = self.base.nodes[0];
        let vs = self.base.volt_source as usize;
        st.stamp_voltage_source_dynamic(0, n0, vs);
    }

    fn do_step(&mut self, st: &mut State) {
        let n0 = self.base.nodes[0];
        let vs = self.base.volt_source as usize;
        st.update_voltage_source(0, n0, vs, self.v);
    }

    fn reset(&mut self) {
        self.frequency = self.min_f;
        self.freq_time = 0.0;
        self.dir = 1;
        // Force `set_params` on the first iteration: `reset` has no `State`.
        self.saved_time_step = -1.0;
        self.v = 0.0;
        self.base.curcount = 0.0;
    }

    fn start_iteration(&mut self, st: &mut State) {
        if st.time_step != self.saved_time_step {
            self.set_params(st.time_step);
        }
        self.v = self.freq_time.sin() * self.max_v;
        self.freq_time += self.frequency * 2.0 * std::f64::consts::PI * st.time_step;
        self.frequency = self.frequency * self.fmul + self.fadd;
        if self.frequency >= self.max_f && self.dir == 1 {
            if self.bidirectional() {
                self.fadd = -self.fadd;
                self.fmul = 1.0 / self.fmul;
                self.dir = -1;
            } else {
                self.frequency = self.min_f;
            }
        }
        if self.frequency <= self.min_f && self.dir == -1 {
            self.fadd = -self.fadd;
            self.fmul = 1.0 / self.fmul;
            self.dir = 1;
        }
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_power(&self) -> f64 {
        -self.get_voltage_diff() * self.base.current
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = if self.logarithmic() {
            "sweep (log)"
        } else {
            "sweep (linear)"
        }
        .to_string();
        arr[1] = format!("I = {}", units::get_current_dtext(self.get_current()));
        arr[2] = format!("V = {}", units::get_voltage_text(self.base.volts[0]));
        arr[3] = format!("f = {}", units::get_unit_text(self.frequency, "Hz"));
        arr[4] = format!(
            "range = {} .. {}",
            units::get_unit_text(self.min_f, "Hz"),
            units::get_unit_text(self.max_f, "Hz")
        );
        arr[5] = format!("time = {}", units::get_unit_text(self.sweep_time, "s"));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox(point1.x, point1.y, point2.x, point2.y);
        self.set_bbox_pts(point1, point2, SWEEP_CIRCLE_SIZE);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        let lead1 = self.base.lead1;
        draw_thick_line(d, point1, lead1);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            crate::color::Color::GRAY
        };
        d.set_color(&col);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        let (xc, yc) = (point2.x, point2.y);
        draw_thick_circle(d, xc as f64, yc as f64, SWEEP_CIRCLE_SIZE);
        self.adjust_bbox(
            xc - SWEEP_CIRCLE_SIZE as i32,
            yc - SWEEP_CIRCLE_SIZE as i32,
            xc + SWEEP_CIRCLE_SIZE as i32,
            yc + SWEEP_CIRCLE_SIZE as i32,
        );

        // A sine whose wavelength tracks the sweep position; while paused the
        // original used a wall-clock animation instead, which a headless core
        // has no equivalent of, so the static form is drawn.
        let xl = 10;
        let wl = 8.0;
        let w = if ctx.s.sim_running && self.max_f != self.min_f {
            1.0 + 2.0 * (self.frequency - self.min_f) / (self.max_f - self.min_f)
        } else {
            2.0
        };
        d.set_line_width(3.0);
        let mut prev: Option<Point> = None;
        for i in -xl..=xl {
            let yy =
                yc + (0.95 * ((i as f64) * std::f64::consts::PI * w / xl as f64).sin() * wl) as i32;
            let p = Point::new(xc + i, yy);
            if let Some(q) = prev {
                d.draw_line(q.x, q.y, p.x, p.y);
            }
            prev = Some(p);
        }
        d.set_line_width(1.0);

        if ctx.s.show_values && (self.base.dx == 0 || self.base.dy == 0) {
            let s = units::get_short_unit_text(self.frequency, "Hz");
            self.draw_values(d, ctx, &s, SWEEP_CIRCLE_SIZE);
        }
        self.draw_posts(d, ctx);
        let cc = self.update_dot_count(ctx);
        if !ctx.is_dragging() {
            self.draw_dots_range(d, ctx, point1, lead1, cc);
        }
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("Min Frequency (Hz)", self.min_f)),
            1 => Some(crate::elm::EditInfo::text("Max Frequency (Hz)", self.max_f)),
            2 => Some(crate::elm::EditInfo::text(
                "Sweep Time (s)",
                self.sweep_time,
            )),
            3 => Some(crate::elm::EditInfo::checkbox(
                "Logarithmic",
                0.0,
                self.logarithmic(),
            )),
            4 => Some(crate::elm::EditInfo::text("Max Voltage", self.max_v)),
            5 => Some(crate::elm::EditInfo::checkbox(
                "Bidirectional",
                0.0,
                self.bidirectional(),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        let maxfreq = 1.0 / (8.0 * st.time_step);
        match n {
            0 => self.min_f = ei.value.min(maxfreq),
            1 => self.max_f = ei.value.min(maxfreq),
            2 => self.sweep_time = ei.value,
            3 => {
                self.base.flags &= !SWEEP_FLAG_LOG;
                if ei.checked() {
                    self.base.flags |= SWEEP_FLAG_LOG;
                }
            }
            4 => self.max_v = ei.value,
            5 => {
                self.base.flags &= !SWEEP_FLAG_BIDIR;
                if ei.checked() {
                    self.base.flags |= SWEEP_FLAG_BIDIR;
                }
            }
            _ => return,
        }
        self.set_params(st.time_step);
    }
}

// ===========================================================================
// Amplitude / frequency modulated sources
// ===========================================================================

/// `AMElm`/`FMElm` share this flag: the original pre-2.x files used a cosine.
const MOD_FLAG_COS: i32 = 2;
/// `AMElm.circleSize`.
const MOD_CIRCLE_SIZE: f64 = 17.0;

/// `AMElm` — an amplitude-modulated voltage source.
pub struct AMElm {
    pub base: crate::elm::Base,
    pub carrier_freq: f64,
    pub signal_freq: f64,
    pub max_voltage: f64,
    pub freq_time_zero: f64,
}

impl AMElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = AMElm {
            base: crate::elm::Base::at(x, y),
            carrier_freq: 1000.0,
            signal_freq: 40.0,
            max_voltage: 5.0,
            freq_time_zero: 0.0,
        };
        e.reset();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = AMElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            carrier_freq: toks.next_f64().unwrap_or(1000.0),
            signal_freq: toks.next_f64().unwrap_or(40.0),
            max_voltage: toks.next_f64().unwrap_or(5.0),
            freq_time_zero: 0.0,
        };
        e.base.flags &= !MOD_FLAG_COS;
        e.reset();
        e
    }

    /// `AMElm.getVoltage`.
    pub fn get_voltage(&self, st: &State) -> f64 {
        let w = 2.0 * std::f64::consts::PI * (st.t - self.freq_time_zero);
        ((w * self.signal_freq).sin() + 1.0) / 2.0
            * (w * self.carrier_freq).sin()
            * self.max_voltage
    }
}

impl Elm for AMElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Am
    }
    fn dump_type(&self) -> i32 {
        200
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {}",
            self.dump_base(),
            self.carrier_freq,
            self.signal_freq,
            self.max_voltage
        )
    }

    fn post_count(&self) -> usize {
        1
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn has_ground_connection(&self, _n1: usize) -> bool {
        true
    }

    fn set_points(&mut self) {
        self.base_set_points();
        if self.base.dn != 0.0 {
            self.base.lead1 = interp_point(
                self.base.point1,
                self.base.point2,
                1.0 - MOD_CIRCLE_SIZE / self.base.dn,
            );
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n0 = self.base.nodes[0];
        let vs = self.base.volt_source as usize;
        st.stamp_voltage_source_dynamic(0, n0, vs);
    }

    fn do_step(&mut self, st: &mut State) {
        let v = self.get_voltage(st);
        let n0 = self.base.nodes[0];
        let vs = self.base.volt_source as usize;
        st.update_voltage_source(0, n0, vs, v);
    }

    fn reset(&mut self) {
        self.freq_time_zero = 0.0;
        self.base.curcount = 0.0;
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_power(&self) -> f64 {
        -self.get_voltage_diff() * self.base.current
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "AM Source".to_string();
        arr[1] = format!("I = {}", units::get_current_text(self.get_current()));
        arr[2] = format!("V = {}", units::get_voltage_text(self.get_voltage_diff()));
        arr[3] = format!("cf = {}", units::get_unit_text(self.carrier_freq, "Hz"));
        arr[4] = format!("sf = {}", units::get_unit_text(self.signal_freq, "Hz"));
        arr[5] = format!("Vmax = {}", units::get_voltage_text(self.max_voltage));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.draw_mod_source(d, ctx, "AM");
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("Max Voltage", self.max_voltage)),
            1 => Some(crate::elm::EditInfo::text(
                "Carrier Frequency (Hz)",
                self.carrier_freq,
            )),
            2 => Some(crate::elm::EditInfo::text(
                "Signal Frequency (Hz)",
                self.signal_freq,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 => self.max_voltage = ei.value,
            1 => self.carrier_freq = ei.value,
            2 => self.signal_freq = ei.value,
            _ => {}
        }
    }
}

impl AMElm {
    fn draw_mod_source(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx, label: &str) {
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox(point1.x, point1.y, point2.x, point2.y);
        self.set_bbox_pts(point1, point2, MOD_CIRCLE_SIZE);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        let lead1 = self.base.lead1;
        draw_thick_line(d, point1, lead1);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.white_color.clone()
        };
        d.set_color(&col);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        d.set_font(12.0, false);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string(label, point2.x, point2.y);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            crate::color::Color::GRAY
        };
        d.set_color(&col);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        draw_thick_circle(d, point2.x as f64, point2.y as f64, MOD_CIRCLE_SIZE);
        self.adjust_bbox(
            point2.x - MOD_CIRCLE_SIZE as i32,
            point2.y - MOD_CIRCLE_SIZE as i32,
            point2.x + MOD_CIRCLE_SIZE as i32,
            point2.y + MOD_CIRCLE_SIZE as i32,
        );
        self.draw_posts(d, ctx);
        let cc = self.update_dot_count(ctx);
        if !ctx.is_dragging() {
            self.draw_dots_range(d, ctx, point1, lead1, cc);
        }
    }
}

/// `FMElm` — a frequency-modulated voltage source.
pub struct FMElm {
    pub base: crate::elm::Base,
    pub carrier_freq: f64,
    pub signal_freq: f64,
    pub max_voltage: f64,
    pub deviation: f64,
    pub freq_time_zero: f64,
    /// Simulation time of the previous integration step.
    pub last_time: f64,
    /// Accumulated phase, in cycles.
    pub funcx: f64,
}

impl FMElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = FMElm {
            base: crate::elm::Base::at(x, y),
            carrier_freq: 800.0,
            signal_freq: 40.0,
            max_voltage: 5.0,
            deviation: 200.0,
            freq_time_zero: 0.0,
            last_time: 0.0,
            funcx: 0.0,
        };
        e.reset();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = FMElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            carrier_freq: toks.next_f64().unwrap_or(800.0),
            signal_freq: toks.next_f64().unwrap_or(40.0),
            max_voltage: toks.next_f64().unwrap_or(5.0),
            deviation: toks.next_f64().unwrap_or(200.0),
            freq_time_zero: 0.0,
            last_time: 0.0,
            funcx: 0.0,
        };
        e.base.flags &= !MOD_FLAG_COS;
        e.reset();
        e
    }

    /// `FMElm.getVoltage`.
    ///
    /// The phase is integrated per call, so a second call at the same `st.t`
    /// (the original's `draw` did exactly that) contributes nothing.
    pub fn get_voltage(&mut self, st: &State) -> f64 {
        let delta_t = st.t - self.last_time;
        self.last_time = st.t;
        let signal_amplitude =
            (2.0 * std::f64::consts::PI * (st.t - self.freq_time_zero) * self.signal_freq).sin();
        self.funcx += delta_t * (self.carrier_freq + signal_amplitude * self.deviation);
        let w = 2.0 * std::f64::consts::PI * self.funcx;
        w.sin() * self.max_voltage
    }
}

impl Elm for FMElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Fm
    }
    fn dump_type(&self) -> i32 {
        201
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.dump_base(),
            self.carrier_freq,
            self.signal_freq,
            self.max_voltage,
            self.deviation
        )
    }

    fn post_count(&self) -> usize {
        1
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn has_ground_connection(&self, _n1: usize) -> bool {
        true
    }

    fn set_points(&mut self) {
        self.base_set_points();
        if self.base.dn != 0.0 {
            self.base.lead1 = interp_point(
                self.base.point1,
                self.base.point2,
                1.0 - MOD_CIRCLE_SIZE / self.base.dn,
            );
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n0 = self.base.nodes[0];
        let vs = self.base.volt_source as usize;
        st.stamp_voltage_source_dynamic(0, n0, vs);
    }

    fn do_step(&mut self, st: &mut State) {
        let v = self.get_voltage(st);
        let n0 = self.base.nodes[0];
        let vs = self.base.volt_source as usize;
        st.update_voltage_source(0, n0, vs, v);
    }

    fn reset(&mut self) {
        self.freq_time_zero = 0.0;
        self.base.curcount = 0.0;
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_power(&self) -> f64 {
        -self.get_voltage_diff() * self.base.current
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "FM Source".to_string();
        arr[1] = format!("I = {}", units::get_current_text(self.get_current()));
        arr[2] = format!("V = {}", units::get_voltage_text(self.get_voltage_diff()));
        arr[3] = format!("cf = {}", units::get_unit_text(self.carrier_freq, "Hz"));
        arr[4] = format!("sf = {}", units::get_unit_text(self.signal_freq, "Hz"));
        arr[5] = format!("dev = {}", units::get_unit_text(self.deviation, "Hz"));
        arr[6] = format!("Vmax = {}", units::get_voltage_text(self.max_voltage));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox(point1.x, point1.y, point2.x, point2.y);
        self.set_bbox_pts(point1, point2, MOD_CIRCLE_SIZE);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        let lead1 = self.base.lead1;
        draw_thick_line(d, point1, lead1);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.white_color.clone()
        };
        d.set_color(&col);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        d.set_font(12.0, false);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string("FM", point2.x, point2.y);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            crate::color::Color::GRAY
        };
        d.set_color(&col);
        if let Some(c) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&c);
        }
        draw_thick_circle(d, point2.x as f64, point2.y as f64, MOD_CIRCLE_SIZE);
        self.adjust_bbox(
            point2.x - MOD_CIRCLE_SIZE as i32,
            point2.y - MOD_CIRCLE_SIZE as i32,
            point2.x + MOD_CIRCLE_SIZE as i32,
            point2.y + MOD_CIRCLE_SIZE as i32,
        );
        self.draw_posts(d, ctx);
        let cc = self.update_dot_count(ctx);
        if !ctx.is_dragging() {
            self.draw_dots_range(d, ctx, point1, lead1, cc);
        }
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("Max Voltage", self.max_voltage)),
            1 => Some(crate::elm::EditInfo::text(
                "Carrier Frequency (Hz)",
                self.carrier_freq,
            )),
            2 => Some(crate::elm::EditInfo::text(
                "Signal Frequency (Hz)",
                self.signal_freq,
            )),
            3 => Some(crate::elm::EditInfo::text("Deviation (Hz)", self.deviation)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        match n {
            0 => self.max_voltage = ei.value,
            1 => self.carrier_freq = ei.value,
            2 => self.signal_freq = ei.value,
            3 => self.deviation = ei.value,
            _ => {}
        }
    }
}

// ===========================================================================
// Antenna
// ===========================================================================

/// `AntennaElm` — a rail whose voltage is a fixed multi-tone burst plus a slow
/// FM wiggle, the original's stand-in for a received radio signal.
pub struct AntennaElm {
    pub r: RailElm,
    pub fmphase: f64,
}

impl AntennaElm {
    pub fn new(x: i32, y: i32) -> Self {
        AntennaElm {
            r: RailElm::new(x, y, WF_AC),
            fmphase: 0.0,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut r = RailElm::undump(x1, y1, x2, y2, f, toks);
        r.v.waveform = WF_AC;
        AntennaElm { r, fmphase: 0.0 }
    }

    /// `AntennaElm.getVoltage`.
    pub fn get_voltage(&self, st: &State) -> f64 {
        let pi = std::f64::consts::PI;
        let fm = 3.0 * self.fmphase.sin();
        (2.0 * pi * st.t * 3000.0).sin() * (1.3 + (2.0 * pi * st.t * 12.0).sin()) * 3.0
            + (2.0 * pi * st.t * 2710.0).sin() * (1.3 + (2.0 * pi * st.t * 13.0).sin()) * 3.0
            + (2.0 * pi * st.t * 2433.0).sin() * (1.3 + (2.0 * pi * st.t * 14.0).sin()) * 3.0
            + fm
    }
}

impl Elm for AntennaElm {
    fn base(&self) -> &crate::elm::Base {
        &self.r.v.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.r.v.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Antenna
    }
    fn dump_type(&self) -> i32 {
        'A' as i32
    }

    fn dump(&self) -> String {
        self.r.v.dump_with_type('A' as i32)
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
        let v = self.get_voltage(st);
        let n0 = self.r.v.base.nodes[0];
        let vs = self.r.v.base.volt_source as usize;
        st.update_voltage_source(0, n0, vs, v);
    }

    fn step_finished(&mut self, st: &mut State) {
        self.fmphase += 2.0
            * std::f64::consts::PI
            * (2200.0 + (2.0 * std::f64::consts::PI * st.t * 13.0).sin() * 100.0)
            * st.time_step;
    }

    fn get_voltage_diff(&self) -> f64 {
        self.r.get_voltage_diff()
    }

    fn get_power(&self) -> f64 {
        self.r.get_power()
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "antenna".to_string();
        arr[1] = format!("V = {}", units::get_voltage_text(self.base().volts[0]));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, lead1) = (self.r.v.base.point1, self.r.v.base.lead1);
        let dn = self.r.v.base.dn;
        let mut w = ctx.measure("Ant", ctx.s.units_font.0, ctx.s.units_font.1) / 2.0;
        if w > dn * 0.8 {
            w = dn * 0.8;
        }
        let (point2,) = (self.r.v.base.point2,);
        if dn != 0.0 {
            self.r.v.base.lead1 = interp_point(point1, point2, 1.0 - w / dn);
        }
        self.set_bbox_pts(point1, point2, CIRCLE_SIZE);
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
        let (size, bold) = ctx.s.units_font;
        d.set_font(size, bold);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string("Ant", self.r.v.base.x2, self.r.v.base.y2);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        self.draw_posts(d, ctx);
        let cc = self.update_dot_count(ctx);
        if !ctx.is_dragging() {
            self.draw_dots_range(d, ctx, point1, self.r.v.base.lead1, cc);
        }
    }

    fn edit_info(&self, _n: usize) -> Option<crate::elm::EditInfo> {
        None
    }

    fn shortcut(&self) -> char {
        '\0'
    }
}

// ===========================================================================
// Dispatch
// ===========================================================================

/// Dump types this module can build. See [`crate::elm::discrete`] for the
/// dispatch contract: `create_ce` may only consume tokens once the type code
/// has been recognised here.
pub const OWNED_TYPES: &[i32] = &[170, 200, 201, 'A' as i32];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    Some(match tint {
        170 => ElmKind::Sweep,
        200 => ElmKind::Am,
        201 => ElmKind::Fm,
        x if x == 'A' as i32 => ElmKind::Antenna,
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
    _models: &mut crate::models::ModelStore,
    _grid_size: i32,
) -> Option<Box<dyn Elm>> {
    let e: Box<dyn Elm> = match tint {
        170 => Box::new(SweepElm::undump(x1, y1, x2, y2, f, toks)),
        200 => Box::new(AMElm::undump(x1, y1, x2, y2, f, toks)),
        201 => Box::new(FMElm::undump(x1, y1, x2, y2, f, toks)),
        x if x == 'A' as i32 => Box::new(AntennaElm::undump(x1, y1, x2, y2, f, toks)),
        _ => return None,
    };
    Some(e)
}

/// `constructElement` for the sources added by this workstream.
pub fn construct_element(name: &str, x1: i32, y1: i32) -> Option<Box<dyn Elm>> {
    Some(match name {
        "SweepElm" => Box::new(SweepElm::new(x1, y1)) as Box<dyn Elm>,
        "AMElm" => Box::new(AMElm::new(x1, y1)),
        "FMElm" => Box::new(FMElm::new(x1, y1)),
        "AntennaElm" => Box::new(AntennaElm::new(x1, y1)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{dump_circuit, read_circuit};
    use crate::sim::Simulator;

    fn at(t: f64) -> State {
        State {
            t,
            time_step: 5e-6,
            ..State::default()
        }
    }

    #[test]
    fn every_owned_type_round_trips() {
        for body in [
            "170 0 0 64 0 2 20 4000 5 0.1\n",
            "200 0 0 64 0 0 1000 40 5\n",
            "201 0 0 64 0 0 800 40 5 200\n",
            "A 0 0 64 0 0 1 0 0 0 0 0.5\n",
        ] {
            let mut sim = Simulator::new();
            read_circuit(&mut sim, body, 0);
            assert_eq!(sim.elms.len(), 1, "not recognised: {body}");
            let d1 = dump_circuit(&sim);
            let mut sim2 = Simulator::new();
            read_circuit(&mut sim2, &d1, 0);
            let d2 = dump_circuit(&sim2);
            assert_eq!(d1, d2, "not idempotent for {body}");
        }
    }

    #[test]
    fn owned_types_map_to_kinds() {
        assert_eq!(kind_for_type(170), Some(ElmKind::Sweep));
        assert_eq!(kind_for_type(200), Some(ElmKind::Am));
        assert_eq!(kind_for_type(201), Some(ElmKind::Fm));
        assert_eq!(kind_for_type('A' as i32), Some(ElmKind::Antenna));
        for t in OWNED_TYPES {
            assert!(is_ported(*t) && kind_for_type(*t).is_some(), "type {t}");
        }
        assert!(!is_ported(999));
        assert_eq!(kind_for_type(999), None);
    }

    /// `AMElm.getVoltage`: `((sin(w*sf)+1)/2) * sin(w*cf) * A` with
    /// `w = 2*pi*t`.
    #[test]
    fn am_voltage_follows_the_modulation_formula() {
        let mut e = AMElm::new(0, 0);
        e.carrier_freq = 500.0;
        e.signal_freq = 200.0;
        e.max_voltage = 5.0;
        for t in [0.0, 0.00125, 0.0025, 0.007_321] {
            let w = 2.0 * std::f64::consts::PI * t;
            let expect = (w * 200.0).sin().mul_add(1.0, 1.0) / 2.0 * (w * 500.0).sin() * 5.0;
            let got = e.get_voltage(&at(t));
            assert!(
                (got - expect).abs() < 1e-12,
                "t = {t}: got {got}, expected {expect}"
            );
        }
        // At t = 1/(4*sf) the signal term is +1, so the output is the full
        // carrier and can reach the stated amplitude.
        let t = 1.0 / (4.0 * 200.0);
        let w = 2.0 * std::f64::consts::PI * t;
        let got = e.get_voltage(&at(t));
        assert!(
            (got - (w * 500.0).sin() * 5.0).abs() < 1e-12,
            "carrier peak: got {got}"
        );
        assert!(got.abs() <= 5.0 + 1e-12);
    }

    /// `FMElm.getVoltage` integrates the instantaneous frequency
    /// `cf + sin(2*pi*t*sf)*deviation`, so the phase after a step of `dt`
    /// advances by exactly that many cycles.
    #[test]
    fn fm_voltage_integrates_the_instantaneous_frequency() {
        let mut e = FMElm::new(0, 0);
        e.carrier_freq = 800.0;
        e.signal_freq = 40.0;
        e.deviation = 200.0;
        e.max_voltage = 5.0;
        // With no deviation the phase advances at the carrier.
        e.deviation = 0.0;
        let t = 5e-4;
        let v = e.get_voltage(&at(t));
        let expected_cycles = t * 800.0;
        assert!(
            (e.funcx - expected_cycles).abs() < 1e-12,
            "funcx {}",
            e.funcx
        );
        assert!((v - (2.0 * std::f64::consts::PI * expected_cycles).sin() * 5.0).abs() < 1e-12);

        // With deviation the extra cycles are dev*sin(2*pi*t*sf)*dt.
        e.deviation = 200.0;
        e.funcx = 0.0;
        e.last_time = 0.0;
        let dt = 5e-4;
        e.get_voltage(&at(dt));
        let signal = (2.0 * std::f64::consts::PI * dt * 40.0).sin();
        let expected = dt * (800.0 + signal * 200.0);
        assert!((e.funcx - expected).abs() < 1e-12, "funcx {}", e.funcx);
        // Calling again at the same time contributes nothing.
        let before = e.funcx;
        e.get_voltage(&at(dt));
        assert!((e.funcx - before).abs() < 1e-15);
    }

    /// `SweepElm.startIteration` walks the frequency by
    /// `fadd = timeStep*(maxF-minF)/sweepTime` in linear mode and by
    /// `fmul = (maxF/minF)^(timeStep/sweepTime)` in log mode.
    #[test]
    fn sweep_advances_the_frequency_linearly_and_logarithmically() {
        let mut e = SweepElm::new(0, 0);
        e.min_f = 100.0;
        e.max_f = 200.0;
        e.sweep_time = 1.0;
        e.max_v = 5.0;
        e.base.flags = 0; // linear
        e.reset();
        let dt = 0.01;
        let mut st = State {
            time_step: dt,
            ..State::default()
        };
        for i in 1..=50 {
            e.start_iteration(&mut st);
            assert!(
                (e.frequency - (100.0 + i as f64)).abs() < 1e-9,
                "step {i}: f = {}",
                e.frequency
            );
        }
        // The output is the sine at the phase before the advance.
        assert!((e.v - 0.0f64.sin() * 5.0).abs() <= 5.0);

        // Log mode multiplies instead.
        e.base.flags = SWEEP_FLAG_LOG;
        e.reset();
        e.start_iteration(&mut st);
        let expect = 100.0 * (2.0f64).powf(dt / 1.0);
        assert!(
            (e.frequency - expect).abs() / expect < 1e-12,
            "log sweep f = {}, expected {expect}",
            e.frequency
        );
    }

    /// Without the bidirectional flag the sweep restarts at the minimum once it
    /// passes the maximum; with it, the direction reverses.
    #[test]
    fn sweep_bounces_or_restarts_at_the_limits() {
        let mut e = SweepElm::new(0, 0);
        e.min_f = 100.0;
        e.max_f = 101.0;
        e.sweep_time = 1.0;
        e.base.flags = 0;
        e.reset();
        let mut st = State {
            time_step: 0.5,
            ..State::default()
        };
        // One step takes 100 -> 100.5, the next 101 and over the top.
        e.start_iteration(&mut st);
        assert!((e.frequency - 100.5).abs() < 1e-9);
        e.start_iteration(&mut st);
        assert!((e.frequency - 100.0).abs() < 1e-9, "f = {}", e.frequency);

        e.base.flags = SWEEP_FLAG_BIDIR;
        e.reset();
        e.start_iteration(&mut st);
        e.start_iteration(&mut st);
        assert_eq!(e.dir, -1, "bidirectional sweep must turn round");
        // It turns round *at* the maximum, not past it.
        assert!((e.frequency - 101.0).abs() < 1e-9, "f = {}", e.frequency);
    }

    /// `AntennaElm.getVoltage`: three amplitude-modulated tones plus a 3 V FM
    /// wiggle.
    #[test]
    fn antenna_voltage_matches_the_three_tone_formula() {
        let e = AntennaElm::new(0, 0);
        let pi = std::f64::consts::PI;
        for t in [0.0, 1e-4, 3.3e-4] {
            let expect = (2.0 * pi * t * 3000.0).sin() * (1.3 + (2.0 * pi * t * 12.0).sin()) * 3.0
                + (2.0 * pi * t * 2710.0).sin() * (1.3 + (2.0 * pi * t * 13.0).sin()) * 3.0
                + (2.0 * pi * t * 2433.0).sin() * (1.3 + (2.0 * pi * t * 14.0).sin()) * 3.0
                + 3.0 * 0.0f64.sin();
            let got = e.get_voltage(&at(t));
            assert!((got - expect).abs() < 1e-9, "t = {t}: {got} vs {expect}");
            assert!(got.abs() <= 3.0 * 2.3 * 3.0 + 3.0);
        }
        // The FM term advances once per timestep.
        let mut e = AntennaElm::new(0, 0);
        assert_eq!(e.fmphase, 0.0);
        e.step_finished(&mut at(0.0));
        assert!((e.fmphase - 2.0 * pi * 2200.0 * 5e-6).abs() < 1e-12);
    }
}

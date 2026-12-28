// SPDX-License-Identifier: GPL-2.0-or-later
//! Measurement elements — a port of CircuitJS1's `ProbeElm`, `TestPointElm`,
//! `AmmeterElm`, `DataRecorderElm`, `StopTriggerElm` and `ScopeElm`
//! (Copyright (C) Paul Falstad and Iain Sharp).
//!
//! The original accumulated period, pulse width and duty cycle with
//! `System.currentTimeMillis()`. A simulation core has no wall clock, so the
//! same measurements are taken against the simulation time; that is the
//! meaningful quantity here anyway.

use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{draw_thick_line, Elm, ElmKind, Measurement, MeasurementRow};
use crate::geom::{interp_point, Point};
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

const PROBE_FLAG_SHOWVOLTAGE: i32 = 1;

/// Meter selectors, from `ProbeElm`.
pub const TP_VOL: i32 = 0;
pub const TP_RMS: i32 = 1;
pub const TP_MAX: i32 = 2;
pub const TP_MIN: i32 = 3;
pub const TP_P2P: i32 = 4;
pub const TP_BIN: i32 = 5;
pub const TP_FRQ: i32 = 6;
pub const TP_PER: i32 = 7;
pub const TP_PWI: i32 = 8;
pub const TP_DUT: i32 = 9;

/// Scale selectors.
pub const SCALE_AUTO: i32 = 0;
pub const SCALE_1: i32 = 1;
pub const SCALE_M: i32 = 2;
pub const SCALE_MU: i32 = 3;

/// Ammeter meter selectors, from `AmmeterElm`.
pub const AM_VOL: i32 = 0;
pub const AM_RMS: i32 = 1;

/// `ProbeElm`.
pub struct ProbeElm {
    pub base: crate::elm::Base,
    pub meter: i32,
    pub units: i32,
    pub scale: i32,
    pub center: Point,
    pub rms_v: f64,
    pub total: f64,
    pub count: f64,
    pub binary_level: f64,
    pub zero_count: i32,
    pub max_v: f64,
    pub last_max_v: f64,
    pub min_v: f64,
    pub last_min_v: f64,
    pub frequency: f64,
    pub period: f64,
    pub pulse_width: f64,
    pub duty_cycle: f64,
    pub selected_value: f64,
    pub increasing_v: bool,
    pub decreasing_v: bool,
    pub period_start: f64,
    pub period_length: f64,
    pub pulse_start: f64,
}

impl ProbeElm {
    pub fn new(x: i32, y: i32) -> Self {
        ProbeElm {
            base: crate::elm::Base::at(x, y),
            meter: TP_VOL,
            units: 0,
            // The default for new elements, set by the constructor.
            scale: SCALE_AUTO,
            center: Point::new(0, 0),
            rms_v: 0.0,
            total: 0.0,
            count: 0.0,
            binary_level: 0.0,
            zero_count: 0,
            max_v: 0.0,
            last_max_v: 0.0,
            min_v: 0.0,
            last_min_v: 0.0,
            frequency: 0.0,
            period: 0.0,
            pulse_width: 0.0,
            duty_cycle: 0.0,
            selected_value: 0.0,
            increasing_v: true,
            decreasing_v: true,
            period_start: 0.0,
            period_length: 0.0,
            pulse_start: 0.0,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = ProbeElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.scale = SCALE_AUTO;
        if let (Some(m), Some(s)) = (toks.next_i32(), toks.next_i32()) {
            e.meter = m;
            e.scale = s;
        }
        e
    }

    pub fn must_show_voltage(&self) -> bool {
        self.base.flags & PROBE_FLAG_SHOWVOLTAGE != 0
    }

    /// Port of `ProbeElm.getMeter()`: the name of the selected reading.
    pub fn meter_name(&self) -> &'static str {
        match self.meter {
            TP_VOL => "V",
            TP_RMS => "V(rms)",
            TP_MAX => "Vmax",
            TP_MIN => "Vmin",
            TP_P2P => "Peak to peak",
            TP_BIN => "Binary",
            TP_FRQ => "Frequency",
            TP_PER => "Period",
            TP_PWI => "Pulse width",
            TP_DUT => "Duty cycle",
            _ => "",
        }
    }

    /// The selected reading — the switch at the head of `draw`, minus the
    /// selectors this element cannot compute.
    ///
    /// `frequency` is deliberately absent: neither the Java nor this port ever
    /// assigns it, so `TP_FRQ` falls through to the instantaneous voltage
    /// rather than reporting a zero that looks like a measurement. The same
    /// goes for the `Period`/`Pulse width`/`Duty cycle` selectors the probe's
    /// edit dialog does not offer; a file can still name them, and the honest
    /// answer for a selector this element has no reading for is the voltage it
    /// is sitting on.
    pub fn selected_reading(&self) -> f64 {
        match self.meter {
            TP_RMS => self.rms_v,
            TP_MAX => self.last_max_v,
            TP_MIN => self.last_min_v,
            TP_P2P => self.last_max_v - self.last_min_v,
            TP_BIN => self.binary_level,
            _ => self.get_voltage_diff(),
        }
    }

    /// Port of `ProbeElm.stepFinished`.
    fn update_stats(&mut self, t: f64) {
        self.count += 1.0;
        let v = self.get_voltage_diff();
        self.total += v * v;

        if v < 2.5 {
            self.binary_level = 0.0;
        } else {
            self.binary_level = 1.0;
        }

        // V going up: track the maximum.
        if v > self.max_v && self.increasing_v {
            self.max_v = v;
            self.increasing_v = true;
            self.decreasing_v = false;
        }
        if v < self.max_v && self.increasing_v {
            self.last_max_v = self.max_v;
            self.period_length = t - self.period_start;
            self.period_start = t;
            self.period = self.period_length;
            self.pulse_width = t - self.pulse_start;
            if self.period_length != 0.0 {
                self.duty_cycle = self.pulse_width / self.period_length;
            }
            self.min_v = v;
            self.increasing_v = false;
            self.decreasing_v = true;

            if self.count > 0.0 {
                self.total /= self.count;
            }
            self.rms_v = self.total.sqrt();
            if self.rms_v.is_nan() {
                self.rms_v = 0.0;
            }
            self.count = 0.0;
            self.total = 0.0;
        }
        if v < self.min_v && self.decreasing_v {
            self.min_v = v;
            self.increasing_v = false;
            self.decreasing_v = true;
        }
        if v > self.min_v && self.decreasing_v {
            self.last_min_v = self.min_v;
            self.pulse_start = t;
            self.max_v = v;
            self.increasing_v = true;
            self.decreasing_v = false;

            if self.count > 0.0 {
                self.total /= self.count;
            }
            self.rms_v = self.total.sqrt();
            if self.rms_v.is_nan() {
                self.rms_v = 0.0;
            }
            self.count = 0.0;
            self.total = 0.0;
        }
        if v == 0.0 {
            self.zero_count += 1;
            if self.zero_count > 5 {
                self.total = 0.0;
                self.rms_v = 0.0;
                self.max_v = 0.0;
                self.min_v = 0.0;
            }
        } else {
            self.zero_count = 0;
        }
    }
}

impl Elm for ProbeElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Probe
    }
    fn dump_type(&self) -> i32 {
        'p' as i32
    }

    fn dump(&self) -> String {
        format!("{} {} {}", self.dump_base(), self.meter, self.scale)
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.center = interp_point(self.base.point1, self.base.point2, 0.5);
    }

    fn step_finished(&mut self, st: &mut State) {
        let t = st.t;
        self.update_stats(t);
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "voltmeter".to_string();
        arr[1] = format!("Vd = {}", units::get_voltage_text(self.get_voltage_diff()));
    }

    /// The probe's live reading.
    ///
    /// The headline follows the meter selector; the rows after it are the
    /// statistics the probe keeps regardless of what it displays. Its own
    /// `selected_value` is not used: the port only writes it inside `draw`, so
    /// outside a paint pass it holds the last displayed value, not the current
    /// one.
    fn measurement(&self) -> Option<Measurement> {
        let label = match self.meter_name() {
            "" => "Probe",
            n => n,
        };
        let unit = match self.meter {
            TP_BIN => "",
            // `TP_FRQ` and the selectors this element has no reading for fall
            // through to the voltage, which `selected_reading` returns.
            _ => "V",
        };
        Some(Measurement::new(
            label,
            "Probe",
            vec![
                MeasurementRow::new("Value", self.selected_reading(), unit),
                MeasurementRow::new("Vrms", self.rms_v, "V"),
                MeasurementRow::new("Vmax", self.last_max_v, "V"),
                MeasurementRow::new("Vmin", self.last_min_v, "V"),
                MeasurementRow::new("Vpp", self.last_max_v - self.last_min_v, "V"),
            ],
        ))
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hs = 8.0;
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox_pts(point1, point2, hs);
        let selected = self.needs_highlight(ctx);
        let dn = self.base.dn;
        let len = if selected || ctx.is_dragging() || self.must_show_voltage() {
            16.0
        } else {
            dn - 32.0
        };
        self.calc_leads(len as i32);
        let (lead1, lead2) = (self.base.lead1, self.base.lead2);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        let c = ctx.voltage_color(self.base.volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, lead2, point2);

        d.set_font(14.0, true);
        if self.must_show_voltage() {
            let vd = self.get_voltage_diff();
            let s = match self.meter {
                TP_VOL => units::get_unit_text_with_scale(vd, "V", self.scale),
                TP_RMS => units::get_unit_text_with_scale(self.rms_v, "V(rms)", self.scale),
                TP_MAX => units::get_unit_text_with_scale(self.last_max_v, "Vpk", self.scale),
                TP_MIN => units::get_unit_text_with_scale(self.last_min_v, "Vmin", self.scale),
                TP_P2P => units::get_unit_text_with_scale(
                    self.last_max_v - self.last_min_v,
                    "Vpp",
                    self.scale,
                ),
                TP_BIN => units::show_format(self.binary_level),
                TP_FRQ => units::show_format(self.frequency),
                TP_PER => units::show_format(self.period),
                TP_PWI => units::show_format(self.pulse_width),
                TP_DUT => units::show_format(self.duty_cycle),
                _ => String::new(),
            };
            self.selected_value = vd;
            self.draw_values(d, ctx, &s, 4.0);
        }
        // The `+` marker showing probe polarity.
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        let (size, bold) = ctx.s.units_font;
        d.set_font(size, bold);
        let mut plus = crate::geom::interp_point_offset(
            point1,
            point2,
            (dn / 2.0 - len / 2.0 - 4.0) / dn,
            -10.0 * self.base.dsign as f64,
        );
        if self.base.y2 > self.base.y {
            plus.y += 4;
        }
        if self.base.y > self.base.y2 {
            plus.y += 3;
        }
        let w = ctx.measure("+", size, bold);
        d.draw_string("+", plus.x - (w / 2.0) as i32, plus.y);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::checkbox(
                "Show Value",
                0.0,
                self.must_show_voltage(),
            )),
            1 => Some(crate::elm::EditInfo::choice(
                "Value",
                vec![
                    "Voltage".to_string(),
                    "RMS Voltage".to_string(),
                    "Max Voltage".to_string(),
                    "Min Voltage".to_string(),
                    "P2P Voltage".to_string(),
                    "Binary Value".to_string(),
                ],
                self.meter,
            )),
            2 => Some(crate::elm::EditInfo::choice(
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
                self.base.flags = PROBE_FLAG_SHOWVOLTAGE;
            } else {
                self.base.flags &= !PROBE_FLAG_SHOWVOLTAGE;
            }
        }
        if n == 1 {
            self.meter = ei.selected();
        }
        if n == 2 {
            self.scale = ei.selected();
        }
    }
}

// ===========================================================================
// Test point
// ===========================================================================

/// `TestPointElm` — a single-post probe that reports voltage, RMS, peak,
/// peak-to-peak, a binary level, frequency, period, pulse width and duty cycle.
///
/// The original took the period and pulse width from
/// `System.currentTimeMillis()`; there is no wall clock in the simulation core,
/// so they are taken from simulation time, which is what the user is actually
/// looking at. The statistics are only advanced once per `timeStepCount`, which
/// is what makes them independent of the sub-iteration count.
pub struct TestPointElm {
    pub base: crate::elm::Base,
    pub meter: i32,
    pub zero_count: i32,
    pub rms_v: f64,
    pub total: f64,
    pub count: f64,
    pub max_v: f64,
    pub last_max_v: f64,
    pub min_v: f64,
    pub last_min_v: f64,
    pub frequency: f64,
    pub period: f64,
    pub binary_level: f64,
    pub pulse_width: f64,
    pub duty_cycle: f64,
    pub selected_value: f64,
    pub last_step_count: usize,
    pub increasing_v: bool,
    pub decreasing_v: bool,
    pub period_start: f64,
    pub period_length: f64,
    pub pulse_start: f64,
}

impl TestPointElm {
    pub fn new(x: i32, y: i32) -> Self {
        TestPointElm {
            base: crate::elm::Base::at(x, y),
            meter: TP_VOL,
            zero_count: 0,
            rms_v: 0.0,
            total: 0.0,
            count: 0.0,
            max_v: 0.0,
            last_max_v: 0.0,
            min_v: 0.0,
            last_min_v: 0.0,
            frequency: 0.0,
            period: 0.0,
            binary_level: 0.0,
            pulse_width: 0.0,
            duty_cycle: 0.0,
            selected_value: 0.0,
            last_step_count: 0,
            increasing_v: true,
            decreasing_v: true,
            period_start: 0.0,
            period_length: 0.0,
            pulse_start: 0.0,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = TestPointElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.meter = toks.next_i32().unwrap_or(TP_VOL);
        e
    }

    pub fn meter_name(&self) -> &'static str {
        match self.meter {
            TP_VOL => "V",
            TP_RMS => "V(rms)",
            TP_MAX => "Vmax",
            TP_MIN => "Vmin",
            TP_P2P => "Peak to peak",
            TP_BIN => "Binary",
            TP_FRQ => "Frequency",
            TP_PER => "Period",
            TP_PWI => "Pulse width",
            TP_DUT => "Duty cycle",
            _ => "",
        }
    }

    /// The suffix for the selected reading — the units `draw` and `getInfo`
    /// print for it.
    pub fn meter_unit(&self) -> &'static str {
        match self.meter {
            TP_FRQ => "Hz",
            TP_PER | TP_PWI => "S",
            TP_BIN | TP_DUT => "",
            _ => "V",
        }
    }

    /// Port of `TestPointElm.stepFinished`.
    fn update_stats(&mut self, t: f64) {
        let v = self.base.volts[0];
        self.count += 1.0;
        self.total += v * v;

        self.binary_level = if v < 2.5 { 0.0 } else { 1.0 };

        // V going up: track the maximum.
        if v > self.max_v && self.increasing_v {
            self.max_v = v;
            self.increasing_v = true;
            self.decreasing_v = false;
        }
        if v < self.max_v && self.increasing_v {
            // Change of direction: the maximum has been reached.
            self.last_max_v = self.max_v;
            self.period_length = t - self.period_start;
            self.period_start = t;
            self.period = self.period_length;
            self.pulse_width = t - self.pulse_start;
            if self.period_length != 0.0 {
                self.duty_cycle = self.pulse_width / self.period_length;
            }
            self.min_v = v;
            self.increasing_v = false;
            self.decreasing_v = true;

            if self.count > 0.0 {
                self.total /= self.count;
            }
            self.rms_v = self.total.sqrt();
            if self.rms_v.is_nan() {
                self.rms_v = 0.0;
            }
            self.count = 0.0;
            self.total = 0.0;
        }
        if v < self.min_v && self.decreasing_v {
            self.min_v = v;
            self.increasing_v = false;
            self.decreasing_v = true;
        }
        if v > self.min_v && self.decreasing_v {
            self.last_min_v = self.min_v;
            self.pulse_start = t;
            self.max_v = v;
            self.increasing_v = true;
            self.decreasing_v = false;

            if self.count > 0.0 {
                self.total /= self.count;
            }
            self.rms_v = self.total.sqrt();
            if self.rms_v.is_nan() {
                self.rms_v = 0.0;
            }
            self.count = 0.0;
            self.total = 0.0;
        }
        // Zero the RMS value if the input stays at zero for a while.
        if v == 0.0 {
            self.zero_count += 1;
            if self.zero_count > 5 {
                self.total = 0.0;
                self.rms_v = 0.0;
                self.max_v = 0.0;
                self.min_v = 0.0;
            }
        } else {
            self.zero_count = 0;
        }

        self.selected_value = match self.meter {
            TP_VOL => v,
            TP_RMS => self.rms_v,
            TP_MAX => self.last_max_v,
            TP_MIN => self.last_min_v,
            TP_P2P => self.last_max_v - self.last_min_v,
            TP_BIN => self.binary_level,
            TP_FRQ => self.frequency,
            TP_PER => self.period,
            TP_PWI => self.pulse_width,
            TP_DUT => self.duty_cycle,
            _ => 0.0,
        };
    }
}

impl Elm for TestPointElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::TestPoint
    }
    fn dump_type(&self) -> i32 {
        368
    }

    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.meter)
    }

    fn post_count(&self) -> usize {
        1
    }

    fn set_points(&mut self) {
        self.base_set_points();
        // The label is centred on the far end; `lead1` is the tail of the stub.
        let w = 20.0;
        if self.base.dn != 0.0 {
            self.base.lead1 =
                interp_point(self.base.point1, self.base.point2, 1.0 - w / self.base.dn);
        } else {
            self.base.lead1 = Point::new(0, 0);
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        if st.time_step_count == self.last_step_count {
            return;
        }
        self.last_step_count = st.time_step_count;
        let t = st.t;
        self.update_stats(t);
    }

    fn get_scope_value(&self, _x: i32) -> f64 {
        self.selected_value
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "Test Point".to_string();
        arr[1] = match self.meter {
            TP_VOL => format!("V = {}", units::get_unit_text(self.base.volts[0], "V")),
            TP_RMS => format!("V(rms) = {}", units::get_unit_text(self.rms_v, "V")),
            TP_MAX => format!("Vmax = {}", units::get_unit_text(self.last_max_v, "Vpk")),
            TP_MIN => format!("Vmin = {}", units::get_unit_text(self.last_min_v, "Vmin")),
            TP_P2P => format!(
                "Vp2p = {}",
                units::get_unit_text(self.last_max_v - self.last_min_v, "Vp2p")
            ),
            TP_BIN => format!("Binary:{}", self.binary_level),
            TP_FRQ => format!("Freq = {}", units::get_unit_text(self.frequency, "Hz")),
            TP_PER => format!("Period = {}", units::get_unit_text(self.period, "S")),
            TP_PWI => format!(
                "Pulse width = {}",
                units::get_unit_text(self.pulse_width, "S")
            ),
            TP_DUT => format!("Duty cycle = {}", units::show_format(self.duty_cycle)),
            _ => String::new(),
        };
    }

    /// The test point's live reading.
    ///
    /// Unlike the probe's, this element's `selected_value` is recomputed in
    /// `update_stats` on every timestep, so it is safe to read here — that is
    /// what the headline is. `frequency` is left out: it is assigned nowhere in
    /// the Java or in this port, so a `Frequency` row would always read zero.
    fn measurement(&self) -> Option<Measurement> {
        let label = match self.meter_name() {
            "" => "Test point",
            n => n,
        };
        Some(Measurement::new(
            label,
            "TestPoint",
            vec![
                MeasurementRow::new("Value", self.selected_value, self.meter_unit()),
                MeasurementRow::new("Vrms", self.rms_v, "V"),
                MeasurementRow::new("Vmax", self.last_max_v, "V"),
                MeasurementRow::new("Vmin", self.last_min_v, "V"),
                MeasurementRow::new("Period", self.period, "S"),
                MeasurementRow::new("Pulse width", self.pulse_width, "S"),
                MeasurementRow::new("Duty cycle", self.duty_cycle, ""),
                MeasurementRow::new("Binary", self.binary_level, ""),
            ],
        ))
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
        let s = "TP";
        if self.base.dn != 0.0 {
            let w = ctx.measure(s, 14.0, hl);
            self.base.lead1 = interp_point(point1, point2, 1.0 - (w / 2.0 + 8.0) / self.base.dn);
        }
        let lead1 = self.base.lead1;
        self.set_bbox(point1.x, point1.y, lead1.x, lead1.y);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string(s, self.base.x2, self.base.y2);
        let val = match self.meter {
            TP_VOL => units::get_unit_text(self.base.volts[0], "V"),
            TP_RMS => units::get_unit_text(self.rms_v, "V(rms)"),
            TP_MAX => units::get_unit_text(self.last_max_v, "Vpk"),
            TP_MIN => units::get_unit_text(self.last_min_v, "Vmin"),
            TP_P2P => units::get_unit_text(self.last_max_v - self.last_min_v, "Vp2p"),
            TP_BIN => format!("{}", self.binary_level),
            TP_FRQ => units::get_unit_text(self.frequency, "Hz"),
            TP_PER => String::new(),
            TP_PWI => units::get_unit_text(self.pulse_width, "S"),
            TP_DUT => units::show_format(self.duty_cycle),
            _ => String::new(),
        };
        if !val.is_empty() {
            d.draw_string(&val, self.base.x2, self.base.y2 + 12);
        }
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        if hl {
            d.set_color(&ctx.s.select_color.clone());
        }
        let lead1 = self.base.lead1;
        draw_thick_line(d, point1, lead1);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n != 0 {
            return None;
        }
        Some(crate::elm::EditInfo::choice(
            "Value",
            vec![
                "Voltage".to_string(),
                "RMS Voltage".to_string(),
                "Max Voltage".to_string(),
                "Min Voltage".to_string(),
                "P2P Voltage".to_string(),
                "Binary Value".to_string(),
            ],
            self.meter,
        ))
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            self.meter = ei.selected();
        }
    }
}

// ===========================================================================
// Ammeter
// ===========================================================================

/// `AmmeterElm.FLAG_SHOWCURRENT`.
const AMMETER_FLAG_SHOWCURRENT: i32 = 1;

/// `AmmeterElm` — a zero-volt source used as a current meter.
///
/// Modelling the meter as a voltage source of 0 V is what makes the reading
/// exact: the branch current of the MNA source *is* the series current, so no
/// approximation is involved.
pub struct AmmeterElm {
    pub base: crate::elm::Base,
    pub meter: i32,
    pub scale: i32,
    pub zero_count: i32,
    pub rms_i: f64,
    pub total: f64,
    pub count: f64,
    pub max_i: f64,
    pub last_max_i: f64,
    pub min_i: f64,
    pub last_min_i: f64,
    pub selected_value: f64,
    pub increasing_i: bool,
    pub decreasing_i: bool,
    pub mid: Point,
}

impl AmmeterElm {
    pub fn new(x: i32, y: i32) -> Self {
        AmmeterElm {
            base: {
                let mut b = crate::elm::Base::at(x, y);
                b.flags = AMMETER_FLAG_SHOWCURRENT;
                b
            },
            meter: 0,
            scale: SCALE_AUTO,
            zero_count: 0,
            rms_i: 0.0,
            total: 0.0,
            count: 0.0,
            max_i: 0.0,
            last_max_i: 0.0,
            min_i: 0.0,
            last_min_i: 0.0,
            selected_value: 0.0,
            increasing_i: true,
            decreasing_i: true,
            mid: Point::new(0, 0),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = AmmeterElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.base.flags = f;
        e.scale = SCALE_AUTO;
        // The original crashed on a missing token and carried on with the
        // defaults through a try/catch.
        if let Some(m) = toks.next_i32() {
            e.meter = m;
        }
        if let Some(s) = toks.next_i32() {
            e.scale = s;
        }
        e
    }

    pub fn must_show_current(&self) -> bool {
        self.base.flags & AMMETER_FLAG_SHOWCURRENT != 0
    }

    pub fn meter_name(&self) -> &'static str {
        match self.meter {
            0 => "I",
            1 => "Irms",
            _ => "",
        }
    }

    /// Port of `AmmeterElm.stepFinished`.
    fn update_stats(&mut self) {
        let i = self.base.current;
        self.count += 1.0;
        self.total += i * i;

        if i > self.max_i && self.increasing_i {
            self.max_i = i;
            self.increasing_i = true;
            self.decreasing_i = false;
        }
        if i < self.max_i && self.increasing_i {
            self.last_max_i = self.max_i;
            self.min_i = i;
            self.increasing_i = false;
            self.decreasing_i = true;

            if self.count > 0.0 {
                self.total /= self.count;
            }
            self.rms_i = self.total.sqrt();
            if self.rms_i.is_nan() {
                self.rms_i = 0.0;
            }
            self.count = 0.0;
            self.total = 0.0;
        }
        if i < self.min_i && self.decreasing_i {
            self.min_i = i;
            self.increasing_i = false;
            self.decreasing_i = true;
        }
        if i > self.min_i && self.decreasing_i {
            self.last_min_i = self.min_i;
            self.max_i = i;
            self.increasing_i = true;
            self.decreasing_i = false;

            if self.count > 0.0 {
                self.total /= self.count;
            }
            self.rms_i = self.total.sqrt();
            if self.rms_i.is_nan() {
                self.rms_i = 0.0;
            }
            self.count = 0.0;
            self.total = 0.0;
        }
        if i == 0.0 {
            self.zero_count += 1;
            if self.zero_count > 5 {
                self.total = 0.0;
                self.rms_i = 0.0;
                self.max_i = 0.0;
                self.min_i = 0.0;
            }
        } else {
            self.zero_count = 0;
        }

        self.selected_value = match self.meter {
            AM_RMS => self.rms_i,
            _ => self.base.current,
        };
    }
}

impl Elm for AmmeterElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Ammeter
    }
    fn dump_type(&self) -> i32 {
        370
    }

    fn dump(&self) -> String {
        format!("{} {} {}", self.dump_base(), self.meter, self.scale)
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn is_wire(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.mid = interp_point(self.base.point1, self.base.point2, 0.6);
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
        let vs = self.base.volt_source as usize;
        st.stamp_voltage_source(n0, n1, vs, 0.0);
    }

    fn step_finished(&mut self, _st: &mut State) {
        self.update_stats();
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_power(&self) -> f64 {
        0.0
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "Ammeter".to_string();
        arr[1] = match self.meter {
            AM_RMS => format!("Irms = {}", units::get_unit_text(self.rms_i, "A")),
            _ => format!("I = {}", units::get_unit_text(self.base.current, "A")),
        };
    }

    /// The ammeter's live reading: the branch current the MNA source reports,
    /// or the accumulated RMS when the meter is switched to it.
    ///
    /// This is the same pair of quantities `update_stats` keeps in
    /// `selected_value`, read from the fields it was built from.
    fn measurement(&self) -> Option<Measurement> {
        let headline = match self.meter {
            AM_RMS => self.rms_i,
            _ => self.get_current(),
        };
        let label = match self.meter_name() {
            "" => "Ammeter",
            n => n,
        };
        Some(Measurement::new(
            label,
            "Ammeter",
            vec![
                MeasurementRow::new("Value", headline, "A"),
                MeasurementRow::new("Imax", self.last_max_i, "A"),
                MeasurementRow::new("Imin", self.last_min_i, "A"),
            ],
        ))
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox_pts(point1, point2, 3.0);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, point2);
        let mid = self.mid;
        let arrow = self.calc_arrow(point1, mid, 14.0, 7.0);
        d.fill_polygon(&arrow.xpoints, &arrow.ypoints);
        let s = match self.meter {
            AM_RMS => units::get_unit_text_with_scale(self.rms_i, "A(rms)", self.scale),
            _ => units::get_unit_text_with_scale(self.get_current(), "A", self.scale),
        };
        self.draw_values(d, ctx, &s, 4.0);
        self.do_dots(d, ctx);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::choice(
                "Value",
                vec!["Current".to_string(), "RMS Current".to_string()],
                self.meter,
            )),
            1 => Some(crate::elm::EditInfo::choice(
                "Scale",
                vec![
                    "Auto".to_string(),
                    "A".to_string(),
                    "mA".to_string(),
                    "uA".to_string(),
                ],
                self.scale,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            self.meter = ei.selected();
        }
        if n == 1 {
            self.scale = ei.selected();
        }
    }
}

// ===========================================================================
// Data recorder
// ===========================================================================

/// `DataRecorderElm.defaultDataCount`.
pub const DATA_RECORDER_DEFAULT_COUNT: i32 = 10240;

/// `DataRecorderElm` — records the node voltage once per timestep into a ring
/// buffer.
///
/// The original handed the buffer to the browser as a downloaded Blob. There
/// is no download here: [`DataRecorderElm::data_text`] returns exactly the text
/// the original built, so a front end can save it, and
/// [`DataRecorderElm::has_data`] is the flag a menu needs to enable that.
pub struct DataRecorderElm {
    pub base: crate::elm::Base,
    pub data_count: i32,
    pub data_ptr: usize,
    pub data: Vec<f64>,
    pub data_full: bool,
    pub last_time_step_count: usize,
}

impl DataRecorderElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = DataRecorderElm {
            base: crate::elm::Base::at(x, y),
            data_count: 0,
            data_ptr: 0,
            data: Vec::new(),
            data_full: false,
            last_time_step_count: 0,
        };
        e.set_data_count(DATA_RECORDER_DEFAULT_COUNT);
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = DataRecorderElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.set_data_count(toks.next_i32().unwrap_or(DATA_RECORDER_DEFAULT_COUNT));
        e
    }

    /// `DataRecorderElm.setDataCount`.
    pub fn set_data_count(&mut self, ct: i32) {
        self.data_count = ct.max(1);
        self.data = vec![0.0; self.data_count as usize];
        self.data_ptr = 0;
        self.data_full = false;
    }

    /// Number of samples currently held.
    pub fn sample_count(&self) -> usize {
        if self.data_full {
            self.data_count as usize
        } else {
            self.data_ptr
        }
    }

    /// True once at least one sample has been recorded.
    pub fn has_data(&self) -> bool {
        self.data_full || self.data_ptr > 0
    }

    /// The text the original turned into a download.
    pub fn data_text(&self, time_step: f64) -> String {
        let mut s = format!("# time step = {} sec\n", time_step);
        if self.data_full {
            for i in 0..self.data_count as usize {
                s.push_str(&format!(
                    "{}\n",
                    self.data[(i + self.data_ptr) % self.data_count as usize]
                ));
            }
        } else {
            for i in 0..self.data_ptr {
                s.push_str(&format!("{}\n", self.data[i]));
            }
        }
        s
    }
}

impl Elm for DataRecorderElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::DataRecorder
    }
    fn dump_type(&self) -> i32 {
        210
    }

    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.data_count)
    }

    fn post_count(&self) -> usize {
        1
    }

    fn reset(&mut self) {
        self.data_ptr = 0;
        self.data_full = false;
        // `timeStepCount` restarts at zero on a reset, so the guard must too or
        // the first sample after a reset would be dropped.
        self.last_time_step_count = 0;
    }

    fn set_points(&mut self) {
        self.base_set_points();
        if self.base.dn != 0.0 {
            let w = 60.0;
            self.base.lead1 =
                interp_point(self.base.point1, self.base.point2, 1.0 - w / self.base.dn);
        } else {
            self.base.lead1 = Point::new(0, 0);
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        if self.last_time_step_count == st.time_step_count {
            return;
        }
        if self.data.is_empty() {
            return;
        }
        self.data[self.data_ptr] = self.base.volts[0];
        self.data_ptr += 1;
        self.last_time_step_count = st.time_step_count;
        if self.data_ptr >= self.data_count as usize {
            self.data_ptr = 0;
            self.data_full = true;
        }
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "data export".to_string();
        arr[1] = format!("V = {}", units::get_voltage_text(self.base.volts[0]));
        arr[2] = format!("{}/{}", self.sample_count(), self.data_count);
    }

    /// The recorder's live reading: the node voltage it is sampling, plus how
    /// full its buffer is.
    fn measurement(&self) -> Option<Measurement> {
        Some(Measurement::new(
            "data export",
            "DataRecorder",
            vec![
                MeasurementRow::new("Value", self.base.volts[0], "V"),
                MeasurementRow::new("Samples", self.sample_count() as f64, ""),
                MeasurementRow::new("Data points", self.data_count as f64, ""),
                MeasurementRow::new("Has data", if self.has_data() { 1.0 } else { 0.0 }, ""),
            ],
        ))
    }

    /// The payload the original turned into a download, header line and all.
    fn export_text(&self, time_step: f64) -> Option<String> {
        Some(self.data_text(time_step))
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
        let s = "export";
        if self.base.dn != 0.0 {
            let w = ctx.measure(s, 14.0, hl);
            self.base.lead1 = interp_point(point1, point2, 1.0 - (w / 2.0 + 8.0) / self.base.dn);
        }
        let lead1 = self.base.lead1;
        self.set_bbox(point1.x, point1.y, lead1.x, lead1.y);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string(s, self.base.x2, self.base.y2);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(
                crate::elm::EditInfo::text("# of Data Points", self.data_count as f64)
                    .with_dimensionless(true),
            ),
            // The original put a download link here. The core has no UI, so this
            // row reports whether there is anything to export instead.
            1 => Some(crate::elm::EditInfo::button(
                "Download",
                if self.has_data() {
                    "Download Data"
                } else {
                    "No Data Yet"
                },
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 && ei.value > 0.0 {
            self.set_data_count(ei.value as i32);
        }
    }
}

// ===========================================================================
// Stop trigger
// ===========================================================================

/// `StopTriggerElm` — stops the simulation when the node voltage crosses a
/// threshold, optionally after a delay.
///
/// The original called `sim.setSimRunning(false)`. Elements only see [`State`]
/// in this port, which carries no "running" flag, so the stop is signalled
/// through `stop_message` — the channel `Simulator::run_circuit` already polls
/// to abort. The message is deliberately short and untranslated, like the other
/// simulator stop messages.
pub const STOP_TRIGGER_MESSAGE: &str = "stop trigger";

/// `StopTriggerElm` trigger types.
pub const TRIGGER_TYPE_GREATER: i32 = 0;
pub const TRIGGER_TYPE_LESS: i32 = 1;

pub struct StopTriggerElm {
    pub base: crate::elm::Base,
    pub trigger_voltage: f64,
    pub triggered: bool,
    pub stopped: bool,
    pub delay: f64,
    pub trigger_time: f64,
    pub trigger_type: i32,
}

impl StopTriggerElm {
    pub fn new(x: i32, y: i32) -> Self {
        StopTriggerElm {
            base: crate::elm::Base::at(x, y),
            trigger_voltage: 1.0,
            triggered: false,
            stopped: false,
            delay: 0.0,
            trigger_time: 0.0,
            trigger_type: TRIGGER_TYPE_GREATER,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = StopTriggerElm::new(x1, y1);
        e.base = crate::elm::Base::at_points(x1, y1, x2, y2, f);
        e.trigger_voltage = toks.next_f64().unwrap_or(1.0);
        e.trigger_type = toks.next_i32().unwrap_or(0);
        e.delay = toks.next_f64().unwrap_or(0.0);
        e
    }
}

impl Elm for StopTriggerElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::StopTrigger
    }
    fn dump_type(&self) -> i32 {
        408
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {}",
            self.dump_base(),
            self.trigger_voltage,
            self.trigger_type,
            self.delay
        )
    }

    fn post_count(&self) -> usize {
        1
    }

    fn reset(&mut self) {
        self.triggered = false;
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
        self.stopped = false;
        let v = self.base.volts[0];
        let hit = match self.trigger_type {
            TRIGGER_TYPE_LESS => v <= self.trigger_voltage,
            _ => v >= self.trigger_voltage,
        };
        if !self.triggered && hit {
            self.triggered = true;
            self.trigger_time = st.t;
        }
        if self.triggered && st.t >= self.trigger_time + self.delay {
            self.triggered = false;
            self.stopped = true;
            st.stop_message = Some(STOP_TRIGGER_MESSAGE.to_string());
        }
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    /// The trigger's live state: the watched node, its arming, and the flags a
    /// front end needs to show whether the run is about to be stopped.
    ///
    /// `trigger type` is reported as the raw selector (`0` = `>=`, `1` = `<=`),
    /// which is what the file stores.
    fn measurement(&self) -> Option<Measurement> {
        Some(Measurement::new(
            "stop trigger",
            "StopTrigger",
            vec![
                MeasurementRow::new("Value", self.base.volts[0], "V"),
                MeasurementRow::new("Trigger voltage", self.trigger_voltage, "V"),
                MeasurementRow::new("Trigger type", self.trigger_type as f64, ""),
                MeasurementRow::new("Delay", self.delay, "s"),
                MeasurementRow::new("Triggered", if self.triggered { 1.0 } else { 0.0 }, ""),
                MeasurementRow::new("Stopped", if self.stopped { 1.0 } else { 0.0 }, ""),
            ],
        ))
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "stop trigger".to_string();
        arr[1] = format!("V = {}", units::get_voltage_text(self.base.volts[0]));
        arr[2] = format!(
            "Vtrigger = {}",
            units::get_voltage_text(self.trigger_voltage)
        );
        arr[3] = if self.triggered {
            // `getInfo` has no access to the current time in this port, so the
            // stop time is reported rather than the remaining delay.
            format!(
                "stopping at {}",
                units::get_unit_text(self.trigger_time + self.delay, "s")
            )
        } else if self.stopped {
            "stopped".to_string()
        } else {
            "waiting".to_string()
        };
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, _point2) = (self.base.point1, self.base.point2);
        let hl = self.needs_highlight(ctx) || self.stopped;
        d.set_font(14.0, hl);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.white_color.clone()
        };
        d.set_color(&col);
        let s = "trigger";
        if self.base.dn != 0.0 {
            let w = ctx.measure(s, 14.0, hl);
            self.base.lead1 = interp_point(
                point1,
                self.base.point2,
                1.0 - (w / 2.0 + 8.0) / self.base.dn,
            );
        }
        let lead1 = self.base.lead1;
        self.set_bbox(point1.x, point1.y, lead1.x, lead1.y);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string(s, self.base.x2, self.base.y2);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("Voltage", self.trigger_voltage)),
            1 => Some(crate::elm::EditInfo::choice(
                "Trigger Type",
                vec![">=".to_string(), "<=".to_string()],
                self.trigger_type,
            )),
            2 => Some(crate::elm::EditInfo::text("Delay (s)", self.delay)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            self.trigger_voltage = ei.value;
        }
        if n == 1 {
            self.trigger_type = ei.selected();
        }
        if n == 2 {
            self.delay = ei.value;
        }
    }
}

// ===========================================================================
// Undocked scope
// ===========================================================================

/// `ScopeElm` — a zero-post element wrapping a [`crate::scope::Scope`].
///
/// The scope data acquisition lives in [`crate::scope`]; this element only
/// places the scope on the canvas and feeds it samples. The simulator cannot
/// let an element read its plot targets while that element is being mutated, so
/// `Simulator::scopes_time_step` samples the targets first and hands the values
/// over through [`Elm::scope_apply_samples`]; `ScopePlot::time_step` is
/// therefore re-implemented here for pre-read values (it is a dozen lines and
/// keeps `scope.rs` free of a second entry point).
///
/// Rendering the grid, traces and crosshair belongs to a GUI: `draw` only
/// registers the scope's rectangle, and a front end reads [`Elm::scope`] to
/// paint it.
pub struct ScopeElm {
    pub base: crate::elm::Base,
    pub scope: crate::scope::Scope,
}

impl ScopeElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = ScopeElm {
            base: crate::elm::Base::at(x, y),
            scope: crate::scope::Scope::new(),
        };
        e.base.no_diagonal = false;
        e.base.x2 = x + 128;
        e.base.y2 = y + 64;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = ScopeElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            scope: crate::scope::Scope::new(),
        };
        e.base.no_diagonal = false;
        if let Some(s) = toks.next() {
            // The embedded scope is dumped with spaces replaced by underscores
            // and the leading "o " stripped.
            let mut st = Tokens::with_delims(&s, " _");
            // The element list is not reachable from a constructor, so the
            // component's unit class is taken from the value selector instead;
            // `Scope::undump` only uses the list for that.
            let _ = e.scope.undump(&mut st, &[]);
            // `Scope::undump` leaves each plot's pixel speed at zero; the file
            // stores one speed for the whole scope (see `Scope.dump`), so copy
            // it across. Without this a reloaded scope would sample every
            // timestep and dump a zero speed back.
            let speed = e.scope.speed;
            for p in e.scope.plots.iter_mut() {
                p.units = crate::scope::units_for_value(p.value);
                p.scope_plot_speed = speed;
            }
        }
        e.set_points();
        e.scope.reset_graph();
        e
    }

    /// The scope rectangle in circuit coordinates.
    ///
    /// The original transformed into screen pixels here; a core has no viewport,
    /// so the GUI maps this rectangle onto its canvas.
    fn set_scope_rect(&mut self) {
        let b = &self.base;
        let x = b.x.min(b.x2);
        let y = b.y.min(b.y2);
        let w = (b.x2 - b.x).abs();
        let h = (b.y2 - b.y).abs();
        self.scope.rect = crate::geom::Rect::new(x, y, w, h);
    }

    /// Set the element this scope watches, as `ScopeElm.setScopeElm` did.
    pub fn set_scope_elm_index(&mut self, elm: Option<crate::elm::ElmRef>) {
        self.scope.set_elm(elm);
        self.scope.reset_graph();
    }
}

/// Port of `ScopePlot.timeStep` for a value that has already been sampled.
fn scope_plot_sample(p: &mut crate::scope::ScopePlot, v: f64, t: f64, max_time_step: f64) {
    // The AC-coupling filter runs even when DC coupled, so that switching
    // starts from primed state.
    let new_ac_out = p.ac_alpha * (p.ac_last_out + v - p.last_value);
    p.last_value = v;
    p.ac_last_out = new_ac_out;
    let v = if p.is_ac_coupled() { new_ac_out } else { v };

    if p.scope_point_count == 0 || p.min_values.len() != p.scope_point_count {
        return;
    }
    if p.ptr >= p.min_values.len() {
        return;
    }
    // Same contract as `ScopePlot::time_step`: a NaN column is empty, and
    // comparisons against NaN are false, so the first value initialises it.
    if p.min_values[p.ptr].is_nan() {
        p.min_values[p.ptr] = v;
        p.max_values[p.ptr] = v;
    } else {
        if v < p.min_values[p.ptr] {
            p.min_values[p.ptr] = v;
        }
        if v > p.max_values[p.ptr] {
            p.max_values[p.ptr] = v;
        }
    }
    if t - p.last_update_time >= max_time_step * p.scope_plot_speed as f64 {
        p.ptr = (p.ptr + 1) & (p.scope_point_count - 1);
        p.min_values[p.ptr] = v;
        p.max_values[p.ptr] = v;
        p.last_update_time += max_time_step * p.scope_plot_speed as f64;
    }
}

impl Elm for ScopeElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Scope
    }
    fn dump_type(&self) -> i32 {
        403
    }

    fn dump(&self) -> String {
        let s = self.scope.dump(&[]).unwrap_or_default().replace(' ', "_");
        let s = match s.strip_prefix("o_") {
            Some(rest) => rest.to_string(),
            None => s,
        };
        format!("{} {}", self.dump_base(), s)
    }

    fn post_count(&self) -> usize {
        0
    }

    fn can_view_in_scope(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.set_scope_rect();
    }

    fn reset(&mut self) {
        // Port of `ScopeElm.reset`'s `elmScope.resetGraph(true)`. The original
        // read the global sim time when re-basing the sampling clocks; the
        // only reachable caller of this method is `Simulator::reset_action`,
        // which rewinds `t` to 0 before it resets the elements, so 0.0 is
        // exactly what the original observed.
        self.scope.reset_graph_full(0.0);
    }

    fn scope(&self) -> Option<&crate::scope::Scope> {
        Some(&self.scope)
    }

    fn scope_mut(&mut self) -> Option<&mut crate::scope::Scope> {
        Some(&mut self.scope)
    }

    /// Sampling is one entry per plot so that the indices line up with
    /// [`Elm::scope_apply_samples`]; plots without a target element are given
    /// an index no element can have and read as zero.
    fn scope_plot_targets(&self) -> Vec<(crate::elm::ElmRef, i32)> {
        self.scope
            .plots
            .iter()
            .map(|p| (p.elm.unwrap_or(usize::MAX), p.value))
            .collect()
    }

    fn scope_apply_samples(&mut self, vals: &[f64], t: f64, max_time_step: f64) {
        for (i, p) in self.scope.plots.iter_mut().enumerate() {
            let v = vals.get(i).copied().unwrap_or(0.0);
            scope_plot_sample(p, v, t, max_time_step);
        }
        // An undocked scope is drawn by its own element, but its X-Y trace is
        // the same one `Scope.timeStep` fed for a docked scope: `ScopeElm`'s
        // `stepScope` called the embedded scope's `timeStep`, 2D branch and all.
        if self.scope.plot_2d && self.scope.plots.len() >= 2 {
            let x = self.scope.plots[0].last_value;
            let y = self.scope.plots[1].last_value;
            self.scope.xy_push(x, y);
        }
    }

    /// Whether `Simulator::calc_wire_currents` must run after every timestep.
    ///
    /// The Java answered this by asking each plot's target element whether it
    /// is a wire. An element cannot see the element list here, so the answer is
    /// conservative: report true whenever the scope has any plot at all. The
    /// only effect is that wire currents are recomputed every timestep instead
    /// of once at the end of the frame, which is slower but never wrong.
    fn scope_viewing_wire(&self) -> bool {
        !self.scope.plots.is_empty()
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox_pts(point1, point2, 0.0);
        let hl = ctx.needs_highlight(self.base.selected);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.white_color.clone()
        };
        d.set_color(&col);
        let r = self.scope.rect;
        d.draw_rect(r.x, r.y, r.width, r.height);
        self.draw_posts(d, ctx);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "scope".to_string();
        arr[1] = format!("{} traces", self.scope.plots.len());
    }
}

// ===========================================================================
// Dispatch
// ===========================================================================

/// Dump types this module can build.
pub const OWNED_TYPES: &[i32] = &[210, 368, 370, 403, 408];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    Some(match tint {
        210 => ElmKind::DataRecorder,
        368 => ElmKind::TestPoint,
        370 => ElmKind::Ammeter,
        403 => ElmKind::Scope,
        408 => ElmKind::StopTrigger,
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
        210 => Box::new(DataRecorderElm::undump(x1, y1, x2, y2, f, toks)),
        368 => Box::new(TestPointElm::undump(x1, y1, x2, y2, f, toks)),
        370 => Box::new(AmmeterElm::undump(x1, y1, x2, y2, f, toks)),
        403 => Box::new(ScopeElm::undump(x1, y1, x2, y2, f, toks)),
        408 => Box::new(StopTriggerElm::undump(x1, y1, x2, y2, f, toks)),
        _ => return None,
    };
    Some(e)
}

/// `constructElement` for the measurement elements added by this workstream.
pub fn construct_element(name: &str, x1: i32, y1: i32) -> Option<Box<dyn Elm>> {
    Some(match name {
        "DataRecorderElm" => Box::new(DataRecorderElm::new(x1, y1)) as Box<dyn Elm>,
        "TestPointElm" => Box::new(TestPointElm::new(x1, y1)),
        "AmmeterElm" => Box::new(AmmeterElm::new(x1, y1)),
        "ScopeElm" => Box::new(ScopeElm::new(x1, y1)),
        "StopTriggerElm" => Box::new(StopTriggerElm::new(x1, y1)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::registry;
    use crate::parse::{dump_circuit, read_circuit};
    use crate::sim::Simulator;

    /// Read a single-element circuit, dump it, read the dump back and compare.
    /// This goes through `registry::create_ce`, so it checks the dispatch entry
    /// point as well as the element's own serialisation.
    fn assert_round_trips(body: &str) {
        let mut sim = Simulator::new();
        read_circuit(&mut sim, body, 0);
        assert_eq!(sim.elms.len(), 1, "element not recognised: {body}");
        let d1 = dump_circuit(&sim);
        let mut sim2 = Simulator::new();
        read_circuit(&mut sim2, &d1, 0);
        assert_eq!(sim2.elms.len(), 1, "dump not recognised: {d1}");
        let d2 = dump_circuit(&sim2);
        assert_eq!(d1, d2, "dump is not idempotent");
    }

    #[test]
    fn probe_meter_names_match_the_java_get_meter() {
        // `ProbeElm.getMeter()` — the port gained one for the panel's label.
        let expected = [
            (TP_VOL, "V"),
            (TP_RMS, "V(rms)"),
            (TP_MAX, "Vmax"),
            (TP_MIN, "Vmin"),
            (TP_P2P, "Peak to peak"),
            (TP_BIN, "Binary"),
            (TP_FRQ, "Frequency"),
            (TP_PER, "Period"),
            (TP_PWI, "Pulse width"),
            (TP_DUT, "Duty cycle"),
        ];
        let mut e = ProbeElm::new(0, 0);
        for (meter, name) in expected {
            e.meter = meter;
            assert_eq!(e.meter_name(), name, "meter {meter}");
        }
        // A selector the file invented has no name, and the panel falls back to
        // the family name.
        e.meter = 42;
        assert_eq!(e.meter_name(), "");
    }

    /// No measurement reports a frequency: neither the Java nor this port ever
    /// assigns `ProbeElm.frequency`, so a row for it would always read zero.
    #[test]
    fn no_measurement_reports_the_unassigned_frequency() {
        let mut e = ProbeElm::new(0, 0);
        e.base.alloc(2);
        let m = e.measurement().expect("a probe measures");
        assert!(
            m.rows.iter().all(|r| !r.name.contains("Freq")),
            "{:?}",
            m.rows
        );

        let mut tp = TestPointElm::new(0, 0);
        tp.base.alloc(1);
        let m = tp.measurement().expect("a test point measures");
        assert!(
            m.rows.iter().all(|r| !r.name.contains("Freq")),
            "{:?}",
            m.rows
        );
        assert_eq!(tp.frequency, 0.0, "the field stays unassigned");
    }

    /// The trait's `export_text` is the data recorder's own payload, header and
    /// all — the same string `data_text` builds.
    #[test]
    fn export_text_is_the_recorders_payload() {
        let mut e = DataRecorderElm::new(0, 0);
        e.set_data_count(4);
        e.base.alloc(1);
        e.base.volts[0] = 1.25;
        let mut st = State {
            time_step_count: 1,
            time_step: 2.5e-6,
            ..State::default()
        };
        e.step_finished(&mut st);
        let text = e.export_text(st.time_step).expect("a recorder exports");
        assert_eq!(text, e.data_text(2.5e-6));
        assert_eq!(text, "# time step = 0.0000025 sec\n1.25\n");
        // The rows describe the same buffer.
        let m = e.measurement().expect("a recorder measures");
        let samples = m
            .rows
            .iter()
            .find(|r| r.name == "Samples")
            .expect("a Samples row");
        assert_eq!(samples.value, 1.0);
        assert_eq!(
            m.rows
                .iter()
                .find(|r| r.name == "Data points")
                .expect("a capacity row")
                .value,
            4.0
        );
    }

    #[test]
    fn every_owned_type_round_trips() {
        assert_round_trips("210 0 0 64 0 0 512\n");
        assert_round_trips("368 0 0 64 0 0 1\n");
        assert_round_trips("370 0 0 64 0 1 0 0\n");
        assert_round_trips("403 0 0 128 64 0 0_4_0_4096_0.5_1.0_0_1\n");
        assert_round_trips("408 0 0 64 0 0 1 0 0\n");
    }

    #[test]
    fn owned_types_map_to_kinds() {
        assert_eq!(registry::kind_for_type(210), Some(ElmKind::DataRecorder));
        assert_eq!(registry::kind_for_type(368), Some(ElmKind::TestPoint));
        assert_eq!(registry::kind_for_type(370), Some(ElmKind::Ammeter));
        assert_eq!(registry::kind_for_type(403), Some(ElmKind::Scope));
        assert_eq!(registry::kind_for_type(408), Some(ElmKind::StopTrigger));
        for t in OWNED_TYPES {
            assert!(is_ported(*t) && registry::is_ported(*t), "type {t}");
            assert!(kind_for_type(*t).is_some(), "type {t}");
            assert!(registry::kind_for_type(*t).is_some(), "type {t}");
        }
    }

    #[test]
    fn test_point_meters_round_trip_through_edit_info() {
        let mut sim = Simulator::new();
        read_circuit(&mut sim, "368 0 0 64 0 0 3\n", 0);
        let mut st = State::default();
        for meter in [TP_VOL, TP_RMS, TP_MAX, TP_MIN, TP_P2P, TP_BIN] {
            let ei = crate::elm::EditInfo::choice("Value", Vec::new(), meter);
            sim.elms[0].set_edit_value(0, &ei, &mut st);
            let row = sim.elms[0].edit_info(0).expect("row 0");
            assert_eq!(row.selected(), meter);
        }
        // Only one row, and selection is bounded by what it offers.
        assert!(sim.elms[0].edit_info(1).is_none());
    }

    #[test]
    fn ammeter_meter_and_scale_round_trip() {
        let mut sim = Simulator::new();
        read_circuit(&mut sim, "370 0 0 64 0 1 0 2\n", 0);
        let mut st = State::default();
        assert_eq!(sim.elms[0].edit_info(1).unwrap().selected(), SCALE_M);
        let ei = crate::elm::EditInfo::choice("Value", Vec::new(), AM_RMS);
        sim.elms[0].set_edit_value(0, &ei, &mut st);
        assert_eq!(sim.elms[0].edit_info(0).unwrap().selected(), AM_RMS);
        let ei = crate::elm::EditInfo::choice("Scale", Vec::new(), SCALE_MU);
        sim.elms[0].set_edit_value(1, &ei, &mut st);
        assert_eq!(sim.elms[0].edit_info(1).unwrap().selected(), SCALE_MU);
        assert_eq!(sim.elms[0].dump(), "370 0 0 64 0 1 1 3");
    }

    #[test]
    fn ammeter_is_a_wire_that_stamps_a_voltage_source() {
        let mut sim = Simulator::new();
        read_circuit(&mut sim, "370 0 0 64 0 1 0 0\n", 0);
        let e = &sim.elms[0];
        assert!(e.is_wire(), "the current must have somewhere to come from");
        assert_eq!(e.voltage_source_count(), 1);
        assert_eq!(e.kind(), ElmKind::Ammeter);
        // Zero volts across it, so it does not disturb the circuit.
        assert_eq!(e.get_power(), 0.0);
    }

    #[test]
    fn data_recorder_ring_buffer_wraps_at_data_count() {
        let mut e = DataRecorderElm::new(0, 0);
        e.set_data_count(8);
        e.base.alloc(1);
        assert_eq!(e.data.len(), 8);
        let mut st = State::default();
        for i in 0..10 {
            st.time_step_count = i + 1;
            st.t = (i + 1) as f64;
            e.base.volts[0] = i as f64;
            e.step_finished(&mut st);
        }
        // Ten samples into an eight-deep ring: full, pointer back at 2.
        assert!(e.data_full);
        assert_eq!(e.data_ptr, 2);
        assert_eq!(e.sample_count(), 8);
        assert!(e.has_data());
        // The dump starts at the write pointer and runs to the end of the
        // ring, which is what the original downloaded.
        let text = e.data_text(5e-6);
        let lines: Vec<&str> = text.lines().skip(1).collect();
        assert_eq!(lines, vec!["2", "3", "4", "5", "6", "7", "8", "9"]);
    }

    #[test]
    fn data_recorder_only_samples_once_per_time_step() {
        let mut e = DataRecorderElm::new(0, 0);
        e.set_data_count(4);
        e.base.alloc(1);
        e.base.volts[0] = 1.5;
        let mut st = State {
            time_step_count: 1,
            ..State::default()
        };
        // Several sub-iterations inside one timestep must record once.
        for _ in 0..5 {
            e.step_finished(&mut st);
        }
        assert_eq!(e.sample_count(), 1);
        st.time_step_count = 2;
        e.step_finished(&mut st);
        assert_eq!(e.sample_count(), 2);
    }

    #[test]
    fn data_recorder_data_count_is_editable_and_bounded() {
        let mut e = DataRecorderElm::new(0, 0);
        assert_eq!(e.data_count, DATA_RECORDER_DEFAULT_COUNT);
        let mut st = State::default();
        let mut ei = crate::elm::EditInfo::text("# of Data Points", 64.0);
        e.set_edit_value(0, &ei, &mut st);
        assert_eq!(e.data_count, 64);
        assert_eq!(e.data.len(), 64);
        // A non-positive count is ignored.
        ei.value = 0.0;
        e.set_edit_value(0, &ei, &mut st);
        assert_eq!(e.data_count, 64);
    }

    #[test]
    fn stop_trigger_fires_once_and_stays_fired() {
        let mut e = StopTriggerElm::new(0, 0);
        e.base.alloc(1);
        e.trigger_voltage = 5.0;
        let mut st = State::default();
        e.base.volts[0] = 1.0;
        e.step_finished(&mut st);
        assert!(!e.triggered && !e.stopped && st.stop_message.is_none());

        e.delay = 1e-3;
        st.t = 1.0;
        e.base.volts[0] = 5.0;
        e.step_finished(&mut st);
        assert!(e.triggered, "crossing the threshold arms the trigger");
        assert_eq!(e.trigger_time, 1.0);
        assert!(st.stop_message.is_none(), "the delay has not elapsed");
        st.t = 1.000_5;
        e.step_finished(&mut st);
        assert!(e.triggered && st.stop_message.is_none());
        // Once the delay elapses the run stops; the original stopped in the
        // same call, so `triggered` clears immediately.
        st.t = 1.001;
        e.step_finished(&mut st);
        assert!(e.stopped && !e.triggered);
        assert_eq!(st.stop_message.as_deref(), Some(STOP_TRIGGER_MESSAGE));
    }

    #[test]
    fn stop_trigger_delay_is_measured_from_the_crossing() {
        let mut e = StopTriggerElm::new(0, 0);
        e.base.alloc(1);
        e.trigger_voltage = 5.0;
        e.delay = 0.5;
        let mut st = State::default();
        e.base.volts[0] = 6.0;
        st.t = 2.0;
        e.step_finished(&mut st);
        assert!(e.triggered);
        assert!(st.stop_message.is_none(), "must wait out the delay");
        st.t = 2.499_999;
        e.step_finished(&mut st);
        assert!(st.stop_message.is_none(), "still inside the delay");
        st.t = 2.5;
        e.step_finished(&mut st);
        assert!(e.stopped);
        assert_eq!(st.stop_message.as_deref(), Some(STOP_TRIGGER_MESSAGE));
    }

    #[test]
    fn stop_trigger_less_than_type_fires_on_a_falling_edge() {
        let mut e = StopTriggerElm::new(0, 0);
        e.base.alloc(1);
        e.trigger_voltage = 1.0;
        e.trigger_type = TRIGGER_TYPE_LESS;
        let mut st = State::default();
        e.base.volts[0] = 2.0;
        e.step_finished(&mut st);
        assert!(!e.triggered);
        e.base.volts[0] = 0.5;
        e.step_finished(&mut st);
        // No delay, so the stop happens in the same call.
        assert!(e.stopped);
        assert_eq!(st.stop_message.as_deref(), Some(STOP_TRIGGER_MESSAGE));
    }

    #[test]
    fn test_point_rms_of_a_sine_is_amplitude_over_root_two() {
        let mut e = TestPointElm::new(0, 0);
        e.base.alloc(1);
        e.meter = TP_RMS;
        let a = 10.0;
        let f = 100.0;
        let dt = 5e-6;
        let mut st = State::default();
        for i in 0..40_000 {
            let t = i as f64 * dt;
            e.base.volts[0] = a * (2.0 * std::f64::consts::PI * f * t).sin();
            st.t = t;
            st.time_step_count = i + 1;
            e.step_finished(&mut st);
        }
        // Mean square of a sine is A^2/2, so the RMS is A/sqrt(2).
        let expected = a / 2f64.sqrt();
        assert!(
            (e.rms_v - expected).abs() / expected < 0.01,
            "expected {expected}, got {}",
            e.rms_v
        );
        assert!(
            (e.selected_value - e.rms_v).abs() < 1e-12,
            "the meter must report the RMS"
        );
    }

    #[test]
    fn test_point_peak_and_p2p_of_a_square_wave() {
        let mut e = TestPointElm::new(0, 0);
        e.base.alloc(1);
        e.meter = TP_P2P;
        let dt = 5e-6;
        let mut st = State::default();
        // 1 kHz square wave, 0..4 V, 10 cycles.
        for i in 0..20_000 {
            let t = i as f64 * dt;
            let phase = (2.0 * std::f64::consts::PI * 1000.0 * t) % (2.0 * std::f64::consts::PI);
            e.base.volts[0] = if phase < std::f64::consts::PI {
                0.0
            } else {
                4.0
            };
            st.t = t;
            st.time_step_count = i + 1;
            e.step_finished(&mut st);
        }
        assert!(
            (e.last_max_v - 4.0).abs() < 1e-9,
            "peak should be 4 V, got {}",
            e.last_max_v
        );
        assert!(
            e.last_min_v.abs() < 1e-9,
            "trough should be 0 V, got {}",
            e.last_min_v
        );
        assert!((e.selected_value - 4.0).abs() < 1e-9);
        // A 50% square wave repeats every 1 ms, and its high time is 0.5 ms.
        assert!(
            (e.period - 1.0e-3).abs() < 2.0e-4,
            "period should be about 1 ms, got {}",
            e.period
        );
        assert!(
            (e.duty_cycle - 0.5).abs() < 0.05,
            "duty cycle should be about 0.5, got {}",
            e.duty_cycle
        );
    }

    #[test]
    fn scope_element_dump_strips_the_scope_prefix() {
        let mut sim = Simulator::new();
        read_circuit(&mut sim, "403 10 20 138 84 0 0_4_0_4096_0.5_1.0_0_1\n", 0);
        assert_eq!(sim.elms[0].kind(), ElmKind::Scope);
        assert_eq!(sim.elms[0].post_count(), 0);
        let d = sim.elms[0].dump();
        assert_eq!(d, "403 10 20 138 84 0 0_4_0_4096_0.5_1_0_1");
        let s = sim.elms[0].scope().expect("embedded scope");
        assert_eq!(s.plots.len(), 1);
        assert_eq!(s.plots[0].elm, Some(0));
        assert_eq!(s.plots[0].scope_plot_speed, 4);
        assert_eq!(s.plots[0].value, crate::scope::VAL_VOLTAGE);
        assert_eq!(s.plots[0].scope_point_count, 128);
        assert_eq!(sim.elms[0].scope_plot_targets(), vec![(0, 0)]);
    }

    #[test]
    fn scope_element_samples_into_its_plot_buffer() {
        let mut e = ScopeElm::new(0, 0);
        e.scope.plots.push(crate::scope::ScopePlot::with_value(
            Some(0),
            crate::scope::UNITS_V,
            crate::scope::VAL_VOLTAGE,
            1.0,
        ));
        e.scope.plots[0].scope_plot_speed = 1;
        let max_ts = 5e-6;
        let mut t = 0.0;
        // 128 pixels of one step each, fed a sine that spans a full period.
        for i in 0..128 {
            t += max_ts;
            let v = (i as f64 * 2.0 * std::f64::consts::PI / 128.0).sin();
            e.scope_apply_samples(&[v], t, max_ts);
        }
        let stats = e.scope.stats(0, max_ts).expect("stats");
        assert!(stats.max > 0.99, "max {}", stats.max);
        assert!(stats.min < -0.99, "min {}", stats.min);
    }

    #[test]
    fn scope_without_plots_does_not_ask_for_wire_currents() {
        let e = ScopeElm::new(0, 0);
        assert!(!e.scope_viewing_wire());
    }
}

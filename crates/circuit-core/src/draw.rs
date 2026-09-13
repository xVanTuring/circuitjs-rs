//! The rendering boundary between the core and any GUI.
//!
//! Elements do not know about canvases. Instead each `draw` call appends
//! resolution-independent commands to a [`DisplayList`], which a front-end
//! replays onto whatever surface it has: a Canvas2D context in the browser, a
//! `CGContext` in AppKit, or a test recorder.
//!
//! ```text
//!   element.draw(&mut dl, &mut ctx)  ->  DisplayList  ->  platform renderer
//! ```
//!
//! Keeping this boundary means the browser and the future AppKit build share
//! *all* of the element drawing logic rather than reimplementing 130 shapes
//! each.
//!
//! ## Encoding
//!
//! Commands are a flat `Vec<f64>` — cheap to hand to JavaScript as a
//! `Float64Array` with no per-command allocation. Text payloads live in a side
//! table and are referenced by index, so the numeric stream stays uniform.

use crate::color::Color;

/// Command opcodes. Every opcode is followed by its arguments.
pub mod op {
    pub const END: f64 = 0.0;
    /// r, g, b — sets both stroke and fill.
    pub const COLOR: f64 = 1.0;
    /// text index — sets both stroke and fill to a raw CSS colour.
    pub const COLOR_RAW: f64 = 2.0;
    /// width
    pub const LINE_WIDTH: f64 = 3.0;
    /// size_px, bold
    pub const FONT: f64 = 4.0;
    /// x1, y1, x2, y2
    pub const LINE: f64 = 5.0;
    /// x, y, w, h — stroked
    pub const RECT: f64 = 6.0;
    /// x, y, w, h
    pub const FILL_RECT: f64 = 7.0;
    /// n, x0..xn-1, y0..yn-1 — closed and stroked
    pub const POLYLINE: f64 = 8.0;
    /// n, x0..xn-1, y0..yn-1
    pub const FILL_POLYGON: f64 = 9.0;
    /// x, y, w, h
    pub const FILL_OVAL: f64 = 10.0;
    /// cx, cy, r, a0, a1 — stroked arc
    pub const ARC: f64 = 11.0;
    /// text index, x, y
    pub const TEXT: f64 = 12.0;
    pub const SAVE: f64 = 13.0;
    pub const RESTORE: f64 = 14.0;
    /// a, b, c, d, e, f — multiplies the current transform
    pub const TRANSFORM: f64 = 15.0;
    /// 0 = butt, 1 = round
    pub const LINE_CAP: f64 = 16.0;
    /// a, b ; a == 0 means solid
    pub const LINE_DASH: f64 = 17.0;
    /// x0, y0, x1, y1, r0, g0, b0, r1, g1, b1 — sets the stroke paint only
    pub const GRADIENT: f64 = 18.0;
    /// 0 = start, 1 = center
    pub const TEXT_ALIGN: f64 = 19.0;
    /// 0 = alphabetic, 1 = middle
    pub const TEXT_BASELINE: f64 = 20.0;
    pub const GLOBAL_ALPHA: f64 = 21.0;
    /// x, y, w, h
    pub const CLIP_RECT: f64 = 22.0;
}

/// Measures the advance width of a string.
///
/// The core needs text metrics while laying out labels, but only the platform
/// knows its real font. Implementations should cache — the browser version
/// crosses the wasm boundary for each miss.
pub trait TextMetrics {
    fn measure(&mut self, text: &str, size_px: f64, bold: bool) -> f64;
}

/// A text metrics implementation with no font: approximates each glyph as
/// `0.6em`. Used by headless tests, where exact label placement is irrelevant.
#[derive(Default)]
pub struct ApproxTextMetrics;

impl TextMetrics for ApproxTextMetrics {
    fn measure(&mut self, text: &str, size_px: f64, _bold: bool) -> f64 {
        // Count characters rather than bytes so multi-byte labels are not
        // wildly overestimated.
        text.chars().count() as f64 * size_px * 0.6
    }
}

/// A recorded sequence of drawing commands.
#[derive(Default, Clone)]
pub struct DisplayList {
    ops: Vec<f64>,
    texts: Vec<String>,
    /// Number of save/restore pairs currently open; used to sanity-check that
    /// an element balanced its state changes.
    pub save_depth: i32,
}

impl DisplayList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.ops.clear();
        self.texts.clear();
        self.save_depth = 0;
    }

    /// The raw command stream, ready to be handed to a renderer.
    pub fn ops(&self) -> &[f64] {
        &self.ops
    }

    /// The text payload table referenced by `TEXT`/`COLOR_RAW` commands.
    pub fn texts(&self) -> &[String] {
        &self.texts
    }

    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    fn intern(&mut self, s: &str) -> f64 {
        if let Some(i) = self.texts.iter().position(|t| t == s) {
            return i as f64;
        }
        self.texts.push(s.to_string());
        (self.texts.len() - 1) as f64
    }

    pub fn set_color(&mut self, c: &Color) {
        if c.is_none() {
            self.ops.extend_from_slice(&[op::COLOR_RAW, -1.0]);
            return;
        }
        match c.raw_text() {
            Some(t) => {
                let i = self.intern(t);
                self.ops.extend_from_slice(&[op::COLOR_RAW, i]);
            }
            None => self
                .ops
                .extend_from_slice(&[op::COLOR, c.r as f64, c.g as f64, c.b as f64]),
        }
    }

    pub fn set_line_width(&mut self, w: f64) {
        self.ops.extend_from_slice(&[op::LINE_WIDTH, w]);
    }

    pub fn set_font(&mut self, size_px: f64, bold: bool) {
        self.ops
            .extend_from_slice(&[op::FONT, size_px, if bold { 1.0 } else { 0.0 }]);
    }

    pub fn draw_line(&mut self, x1: i32, y1: i32, x2: i32, y2: i32) {
        self.ops.extend_from_slice(&[
            op::LINE,
            x1 as f64,
            y1 as f64,
            x2 as f64,
            y2 as f64,
        ]);
    }

    pub fn draw_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.ops
            .extend_from_slice(&[op::RECT, x as f64, y as f64, w as f64, h as f64]);
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.ops
            .extend_from_slice(&[op::FILL_RECT, x as f64, y as f64, w as f64, h as f64]);
    }

    /// Mirrors `Graphics.fillOval`, including its quirk of using the *width* to
    /// derive the vertical centre, which only behaves for circles.
    pub fn fill_oval(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.ops
            .extend_from_slice(&[op::FILL_OVAL, x as f64, y as f64, w as f64, h as f64]);
    }

    /// A closed, stroked outline — the original's `drawPolyline`.
    pub fn draw_polyline(&mut self, xs: &[i32], ys: &[i32]) {
        let n = xs.len().min(ys.len());
        self.ops.push(op::POLYLINE);
        self.ops.push(n as f64);
        self.ops.extend(xs[..n].iter().map(|v| *v as f64));
        self.ops.extend(ys[..n].iter().map(|v| *v as f64));
    }

    pub fn fill_polygon(&mut self, xs: &[i32], ys: &[i32]) {
        let n = xs.len().min(ys.len());
        self.ops.push(op::FILL_POLYGON);
        self.ops.push(n as f64);
        self.ops.extend(xs[..n].iter().map(|v| *v as f64));
        self.ops.extend(ys[..n].iter().map(|v| *v as f64));
    }

    pub fn arc(&mut self, cx: f64, cy: f64, r: f64, a0: f64, a1: f64) {
        self.ops
            .extend_from_slice(&[op::ARC, cx, cy, r, a0, a1]);
    }

    pub fn draw_string(&mut self, s: &str, x: i32, y: i32) {
        let i = self.intern(s);
        self.ops
            .extend_from_slice(&[op::TEXT, i, x as f64, y as f64]);
    }

    pub fn save(&mut self) {
        self.save_depth += 1;
        self.ops.push(op::SAVE);
    }

    pub fn restore(&mut self) {
        self.save_depth -= 1;
        self.ops.push(op::RESTORE);
    }

    /// Multiply the current transform (Canvas2D `transform` semantics).
    pub fn transform(&mut self, a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) {
        self.ops
            .extend_from_slice(&[op::TRANSFORM, a, b, c, d, e, f]);
    }

    /// Canvas2D `scale`. Note this *multiplies*; use [`DisplayList::save`] and
    /// [`DisplayList::restore`] around it.
    pub fn scale(&mut self, sx: f64, sy: f64) {
        self.ops
            .extend_from_slice(&[op::TRANSFORM, sx, 0.0, 0.0, sy, 0.0, 0.0]);
    }

    /// Canvas2D `translate`.
    pub fn translate(&mut self, x: f64, y: f64) {
        self.ops
            .extend_from_slice(&[op::TRANSFORM, 1.0, 0.0, 0.0, 1.0, x, y]);
    }

    pub fn set_line_cap_round(&mut self) {
        self.ops.extend_from_slice(&[op::LINE_CAP, 1.0]);
    }

    pub fn set_line_cap_butt(&mut self) {
        self.ops.extend_from_slice(&[op::LINE_CAP, 0.0]);
    }

    pub fn set_line_dash(&mut self, a: f64, b: f64) {
        self.ops.extend_from_slice(&[op::LINE_DASH, a, b]);
    }

    pub fn set_stroke_gradient(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c0: &Color, c1: &Color) {
        self.ops.extend_from_slice(&[
            op::GRADIENT,
            x0,
            y0,
            x1,
            y1,
            c0.r as f64,
            c0.g as f64,
            c0.b as f64,
            c1.r as f64,
            c1.g as f64,
            c1.b as f64,
        ]);
    }

    pub fn set_text_align_center(&mut self) {
        self.ops.extend_from_slice(&[op::TEXT_ALIGN, 1.0]);
    }

    pub fn set_text_align_start(&mut self) {
        self.ops.extend_from_slice(&[op::TEXT_ALIGN, 0.0]);
    }

    pub fn set_text_baseline_middle(&mut self) {
        self.ops.extend_from_slice(&[op::TEXT_BASELINE, 1.0]);
    }

    pub fn set_text_baseline_alphabetic(&mut self) {
        self.ops.extend_from_slice(&[op::TEXT_BASELINE, 0.0]);
    }

    pub fn set_global_alpha(&mut self, a: f64) {
        self.ops.extend_from_slice(&[op::GLOBAL_ALPHA, a]);
    }

    pub fn clip_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.ops
            .extend_from_slice(&[op::CLIP_RECT, x as f64, y as f64, w as f64, h as f64]);
    }

    pub fn end(&mut self) {
        self.ops.push(op::END);
    }
}

/// Per-frame drawing settings shared by every element.
///
/// These mirror the globals the Java elements reached through `sim` and
/// `CircuitElm`, gathered here so drawing stays a pure function of state.
#[derive(Clone, Debug)]
pub struct DrawSettings {
    /// Voltage that maps to the end of the colour scale (`CircuitElm.voltageRange`).
    pub voltage_range: f64,
    pub color_scale: Vec<Color>,
    pub white_color: Color,
    pub select_color: Color,
    pub light_gray_color: Color,
    pub units_font: (f64, bool),
    pub volts_check: bool,
    pub power_check: bool,
    pub show_values: bool,
    pub dots_check: bool,
    pub conventional_current: bool,
    pub sim_running: bool,
    pub power_mult: f64,
    pub current_mult: f64,
    pub euro_resistors: bool,
    pub euro_gates: bool,
    /// White background mode (`printableCheckItem`).
    pub white_background: bool,
}

impl Default for DrawSettings {
    fn default() -> Self {
        let mut s = DrawSettings {
            voltage_range: 5.0,
            color_scale: Vec::new(),
            white_color: Color::WHITE,
            select_color: Color::CYAN,
            light_gray_color: Color::LIGHT_GRAY,
            units_font: (12.0, false),
            volts_check: true,
            power_check: false,
            show_values: true,
            dots_check: true,
            conventional_current: true,
            sim_running: true,
            power_mult: 1.0,
            current_mult: 1.0,
            euro_resistors: false,
            euro_gates: false,
            white_background: false,
        };
        s.rebuild_color_scale(&Color::GREEN, &Color::RED, &Color::GRAY);
        s
    }
}

impl DrawSettings {
    /// Rebuild the 32-entry voltage→colour table, matching
    /// `CircuitElm.setColorScale`.
    pub fn rebuild_color_scale(&mut self, positive: &Color, negative: &Color, neutral: &Color) {
        const COUNT: usize = 32;
        let mut scale = Vec::with_capacity(COUNT);
        for i in 0..COUNT {
            let v = i as f64 * 2.0 / COUNT as f64 - 1.0;
            if v < 0.0 {
                scale.push(Color::mix(neutral, negative, -v));
            } else {
                scale.push(Color::mix(neutral, positive, v));
            }
        }
        self.color_scale = scale;
    }
}

/// Everything an element needs in order to draw one frame.
pub struct DrawCtx<'a> {
    pub s: &'a DrawSettings,
    /// Index of the element currently being drawn, so highlight checks can
    /// compare against `mouse_elm` without the element knowing its own id.
    pub my_index: usize,
    pub mouse_elm: Option<usize>,
    pub plot_y_elm: Option<usize>,
    pub drag_elm: Option<usize>,
    pub metrics: &'a mut dyn TextMetrics,
}

impl DrawCtx<'_> {
    /// Reproduces `CircuitElm.needsHighlight()`.
    pub fn needs_highlight(&self, selected: bool) -> bool {
        self.mouse_elm == Some(self.my_index)
            || selected
            || self.plot_y_elm == Some(self.my_index)
    }

    /// Reproduces `CircuitElm.getVoltageColor`.
    pub fn voltage_color(&self, volts: f64, highlighted: bool) -> Color {
        if highlighted {
            return self.s.select_color.clone();
        }
        if !self.s.volts_check {
            return self.s.white_color.clone();
        }
        let n = self.s.color_scale.len() as f64;
        let mut c = ((volts + self.s.voltage_range) * (n - 1.0) / (self.s.voltage_range * 2.0)) as i32;
        if c < 0 {
            c = 0;
        }
        if c >= n as i32 {
            c = n as i32 - 1;
        }
        self.s.color_scale[c as usize].clone()
    }

    /// Reproduces `CircuitElm.setPowerColor`.
    pub fn power_color(&self, w0: f64, highlighted: bool) -> Option<Color> {
        if !self.s.power_check {
            return None;
        }
        if highlighted {
            return Some(self.s.select_color.clone());
        }
        let w0 = w0 * self.s.power_mult;
        let count = self.s.color_scale.len();
        let mut i = (count as f64 / 2.0 + (count as f64 / 2.0) * -w0) as i32;
        if i < 0 {
            i = 0;
        }
        if i >= count as i32 {
            i = count as i32 - 1;
        }
        Some(self.s.color_scale[i as usize].clone())
    }

    pub fn measure(&mut self, text: &str, size_px: f64, bold: bool) -> f64 {
        self.metrics.measure(text, size_px, bold)
    }

    /// `sim.dragElm == this`.
    pub fn is_dragging(&self) -> bool {
        self.drag_elm == Some(self.my_index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polyline_encoding_is_self_describing() {
        let mut dl = DisplayList::new();
        dl.draw_polyline(&[1, 2, 3], &[4, 5, 6]);
        assert_eq!(dl.ops(), &[op::POLYLINE, 3.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    }

    #[test]
    fn text_is_interned_once() {
        let mut dl = DisplayList::new();
        dl.draw_string("V", 0, 0);
        dl.draw_string("V", 10, 10);
        dl.draw_string("I", 20, 20);
        assert_eq!(dl.texts(), &["V".to_string(), "I".to_string()]);
        assert_eq!(dl.ops()[1], 0.0);
        assert_eq!(dl.ops()[5], 0.0);
        assert_eq!(dl.ops()[9], 1.0);
    }

    #[test]
    fn color_scale_matches_original_size() {
        let s = DrawSettings::default();
        assert_eq!(s.color_scale.len(), 32);
    }
}

//! Oscilloscope data acquisition.
//!
//! The core owns the *data*: per-plot sample buffers, min/max aggregation,
//! AC-coupling filters, and the FFT. Rendering (grids, traces, crosshairs,
//! the settings wheel) belongs to the GUI, which reads the buffers exposed
//! here.
//!
//! Splitting it this way is what lets the browser and a future AppKit build
//! show identical traces without duplicating the acquisition maths.

use crate::elm::{Elm, ElmRef};
use crate::geom::{Point, Rect};
use crate::units;

/// Value selectors, mirroring `Scope.VAL_*`.
pub const VAL_VOLTAGE: i32 = 0;
pub const VAL_IB: i32 = 1;
pub const VAL_IC: i32 = 2;
pub const VAL_CURRENT: i32 = 3;
pub const VAL_IE: i32 = 3;
pub const VAL_VBE: i32 = 4;
pub const VAL_VBC: i32 = 5;
pub const VAL_VCE: i32 = 6;
pub const VAL_POWER: i32 = 7;
/// Pre-2.x `VAL_POWER`, which collided with `VAL_IB`.
pub const VAL_POWER_OLD: i32 = 1;

/// Unit classes, mirroring `Scope.UNITS_*`.
pub const UNITS_V: i32 = 0;
pub const UNITS_A: i32 = 1;
pub const UNITS_W: i32 = 2;
pub const UNITS_OHMS: i32 = 3;
pub const UNITS_COUNT: usize = 4;

pub const V_POSITION_STEPS: i32 = 200;
pub const MIN_MAN_SCALE: f64 = 1e-9;

// Scope flag bits (see the original's `Scope.dump`).
pub const FLAG_SHOW_I: i32 = 1;
pub const FLAG_SHOW_V: i32 = 2;
pub const FLAG_MAX_OFF: i32 = 4;
pub const FLAG_SHOW_FREQ: i32 = 8;
pub const FLAG_MAN_SCALE: i32 = 16;
pub const FLAG_YELM: i32 = 32;
pub const FLAG_PLOT2D: i32 = 64;
pub const FLAG_PLOT_XY: i32 = 128;
pub const FLAG_SHOW_MIN: i32 = 256;
pub const FLAG_SHOW_SCALE: i32 = 512;
pub const FLAG_SHOW_FFT: i32 = 1024;
pub const FLAG_IVALUE: i32 = 2048;
pub const FLAG_PLOTS: i32 = 4096;
pub const FLAG_MAX_SCALE: i32 = 8192;
pub const FLAG_SHOW_RMS: i32 = 16384;
pub const FLAG_SHOW_DUTY: i32 = 32768;
pub const FLAG_LOG_SPECTRUM: i32 = 65536;
pub const FLAG_SHOW_AVG: i32 = 1 << 17;
pub const FLAG_PERPLOTFLAGS: i32 = 1 << 18;
pub const FLAG_PERPLOT_MAN_SCALE: i32 = 1 << 19;

/// Plot colour cycle, matching `ScopePlot.colors`.
pub const PLOT_COLORS: [&str; 8] = [
    "#FF0000", "#FF8000", "#FF00FF", "#7F00FF", "#0000FF", "#0080FF", "#FFFF00", "#00FFFF",
];

pub const PLOT_FLAG_AC: i32 = 1;

/// Radix-2 decimation-in-time FFT, ported from the original `FFT`.
pub struct Fft {
    size: usize,
    bits: u32,
    cos_table: Vec<f64>,
    sin_table: Vec<f64>,
}

impl Fft {
    pub fn new(n: usize) -> Self {
        let bits = (n as f64).log2().round() as u32;
        let half = n / 2;
        let dtheta = -2.0 * std::f64::consts::PI / n as f64;
        let mut cos_table = vec![0.0; half];
        let mut sin_table = vec![0.0; half];
        for i in 0..half {
            cos_table[i] = (dtheta * i as f64).cos();
            sin_table[i] = (dtheta * i as f64).sin();
        }
        Fft {
            size: n,
            bits,
            cos_table,
            sin_table,
        }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn fft(&self, real: &mut [f64], imag: &mut [f64]) {
        let n = real.len();
        let mut j = 0usize;
        let mut n2 = n / 2;
        for i in 1..n.saturating_sub(1) {
            let mut n1 = n2;
            while j >= n1 {
                j -= n1;
                n1 /= 2;
            }
            j += n1;
            if i < j {
                real.swap(i, j);
                imag.swap(i, j);
            }
        }
        n2 = 1;
        for i in 0..self.bits as usize {
            let n1 = n2;
            n2 <<= 1;
            let mut a = 0usize;
            for j in 0..n1 {
                let c = self.cos_table[a];
                let s = self.sin_table[a];
                a += 1 << (self.bits as usize - i - 1);
                let mut k = j;
                while k < n {
                    let t = k + n1;
                    let t1 = c * real[t] - s * imag[t];
                    let t2 = s * real[t] + c * imag[t];
                    real[k + n1] = real[k] - t1;
                    imag[k + n1] = imag[k] - t2;
                    real[k] += t1;
                    imag[k] += t2;
                    k += n2;
                }
            }
        }
    }

    pub fn magnitude(&self, real: f64, imag: f64) -> f64 {
        (real * real + imag * imag).sqrt() / self.size as f64
    }
}

/// One trace on a scope.
#[derive(Clone)]
pub struct ScopePlot {
    pub min_values: Vec<f64>,
    pub max_values: Vec<f64>,
    pub scope_point_count: usize,
    pub ptr: usize,
    pub value: i32,
    /// Simulation timesteps per pixel.
    pub scope_plot_speed: i32,
    pub units: i32,
    pub last_update_time: f64,
    pub last_value: f64,
    pub color: String,
    pub elm: Option<ElmRef>,
    pub man_scale_set: bool,
    pub man_scale: f64,
    pub man_v_position: i32,
    pub grid_mult: f64,
    pub plot_offset: f64,
    pub ac_coupled: bool,
    pub ac_alpha: f64,
    pub ac_last_out: f64,
}

impl ScopePlot {
    pub fn new(elm: Option<ElmRef>, units: i32) -> Self {
        let scope_point_count = 128;
        ScopePlot {
            // The buffers must match `scope_point_count` at all times: a
            // headless run samples scopes without the GUI's resize pass.
            min_values: vec![0.0; scope_point_count],
            max_values: vec![0.0; scope_point_count],
            scope_point_count,
            ptr: 0,
            value: 0,
            scope_plot_speed: 0,
            units,
            last_update_time: 0.0,
            last_value: 0.0,
            color: "#FF0000".to_string(),
            elm,
            man_scale_set: false,
            man_scale: 1.0,
            man_v_position: 0,
            grid_mult: 1.0,
            plot_offset: 0.0,
            ac_coupled: false,
            ac_alpha: 0.9999,
            ac_last_out: 0.0,
        }
    }

    pub fn with_value(elm: Option<ElmRef>, units: i32, value: i32, man_scale: f64) -> Self {
        let mut p = ScopePlot::new(elm, units);
        p.value = value;
        p.man_scale = man_scale;
        if units > UNITS_A {
            p.man_v_position = -V_POSITION_STEPS / 2;
        }
        p
    }

    pub fn start_index(&self, w: usize) -> usize {
        self.ptr + self.scope_point_count - w
    }

    /// Port of `ScopePlot.reset`.
    pub fn reset(&mut self, spc: usize, sp: i32, t: f64, full: bool) {
        let old_spc = self.scope_point_count;
        self.scope_point_count = spc;
        let old_spc = if self.scope_plot_speed != sp { 0 } else { old_spc };
        self.scope_plot_speed = sp;
        self.ac_alpha = 1.0 - 1.0 / (1.15 * sp as f64 * spc as f64);

        let old_min = std::mem::take(&mut self.min_values);
        let old_max = std::mem::take(&mut self.max_values);
        self.min_values = vec![0.0; self.scope_point_count];
        self.max_values = vec![0.0; self.scope_point_count];
        if !old_min.is_empty() && !full {
            for i in 0..self.scope_point_count.min(old_spc.max(1)) {
                if i >= old_spc {
                    break;
                }
                let i1 = (-(i as i64)) as usize & (self.scope_point_count - 1);
                let i2 = (self.ptr as i64 - i as i64) as usize & (old_spc - 1);
                if i2 < old_min.len() && i1 < self.min_values.len() {
                    self.min_values[i1] = old_min[i2];
                    self.max_values[i1] = old_max[i2];
                }
            }
        } else {
            self.last_update_time = t;
        }
        self.ptr = 0;
    }

    /// Port of `ScopePlot.timeStep`.
    pub fn time_step(&mut self, elms: &[Box<dyn Elm>], t: f64, max_time_step: f64) {
        let elm = match self.elm {
            Some(e) => e,
            None => return,
        };
        let v = match elms.get(elm) {
            Some(e) => e.get_scope_value(self.value),
            None => return,
        };
        // First-order IIR high-pass. Always computed, even when DC coupled, so
        // that switching to AC starts from primed state.
        let new_ac_out = self.ac_alpha * (self.ac_last_out + v - self.last_value);
        self.last_value = v;
        self.ac_last_out = new_ac_out;
        let v = if self.is_ac_coupled() { new_ac_out } else { v };

        if self.scope_point_count == 0 || self.min_values.len() != self.scope_point_count {
            return;
        }
        if self.ptr >= self.min_values.len() {
            return;
        }
        if v < self.min_values[self.ptr] {
            self.min_values[self.ptr] = v;
        }
        if v > self.max_values[self.ptr] {
            self.max_values[self.ptr] = v;
        }
        if t - self.last_update_time >= max_time_step * self.scope_plot_speed as f64 {
            self.ptr = (self.ptr + 1) & (self.scope_point_count - 1);
            self.min_values[self.ptr] = v;
            self.max_values[self.ptr] = v;
            self.last_update_time += max_time_step * self.scope_plot_speed as f64;
        }
    }

    pub fn get_unit_text(&self, v: f64) -> String {
        match self.units {
            UNITS_V => units::get_voltage_text(v),
            UNITS_A => units::get_current_text(v),
            UNITS_OHMS => units::get_unit_text(v, units::OHM_STRING),
            UNITS_W => units::get_unit_text(v, "W"),
            _ => String::new(),
        }
    }

    /// Port of `ScopePlot.assignColor`.
    pub fn assign_color(&mut self, count: usize, printable: bool) {
        if count > 0 {
            self.color = PLOT_COLORS[(count - 1) % 8].to_string();
            return;
        }
        match self.units {
            UNITS_V => self.color = crate::color::Color::GREEN.hex_value(),
            UNITS_A => {
                self.color = if printable { "#A0A000" } else { "#FFFF00" }.to_string()
            }
            _ => self.color = if printable { "#000000" } else { "#FFFFFF" }.to_string(),
        }
    }

    pub fn set_ac_coupled(&mut self, b: bool) {
        self.ac_coupled = if self.can_ac_couple() { b } else { false };
    }

    pub fn can_ac_couple(&self) -> bool {
        self.units == UNITS_V
    }

    pub fn is_ac_coupled(&self) -> bool {
        self.ac_coupled
    }

    pub fn plot_flags(&self) -> i32 {
        if self.ac_coupled {
            PLOT_FLAG_AC
        } else {
            0
        }
    }
}

/// A docked or undocked oscilloscope.
#[derive(Clone)]
pub struct Scope {
    pub plots: Vec<ScopePlot>,
    pub elm: Option<ElmRef>,
    pub position: i32,
    /// Simulation timesteps per pixel.
    pub speed: i32,
    pub stack_count: i32,
    pub text: Option<String>,
    pub rect: Rect,
    pub flags: i32,
    pub scale: [f64; UNITS_COUNT],
    pub scale_x: f64,
    pub scale_y: f64,
    pub plot_2d: bool,
    /// Which element this scope is attached to for X/Y plotting.
    pub y_elm: Option<ElmRef>,
    /// Set by the GUI when the user picks this scope.
    pub selected: bool,
    /// Set by the GUI while the plot is too narrow to sample.
    pub scope_point_count: usize,
}

impl Scope {
    pub fn new() -> Self {
        let mut s = Scope {
            plots: Vec::new(),
            elm: None,
            position: 0,
            speed: 0,
            stack_count: 0,
            text: None,
            rect: Rect::new(0, 0, 0, 0),
            flags: 0,
            scale: [0.5, 1.0, 0.5, 0.5],
            scale_x: 0.5,
            scale_y: 1.0,
            plot_2d: false,
            y_elm: None,
            selected: false,
            scope_point_count: 128,
        };
        s.set_flags(0);
        s
    }

    pub fn view_rect(&self) -> Rect {
        self.rect
    }

    pub fn set_elm(&mut self, elm: Option<ElmRef>) {
        self.elm = elm;
        if let Some(p) = self.plots.first_mut() {
            p.elm = elm;
        }
    }

    /// Port of `Scope.setFlags`.
    pub fn set_flags(&mut self, flags: i32) {
        self.flags = flags;
    }

    /// Port of `Scope.getFlags`.
    ///
    /// This is what `dump` writes, and it is not simply `self.flags`: the
    /// original always sets `FLAG_PLOTS` (so a re-read takes the modern path)
    /// and derives `FLAG_PERPLOTFLAGS` from the plots themselves.
    pub fn get_flags(&self) -> i32 {
        let mut flags = self.flags | FLAG_PLOTS;
        if flags & FLAG_MAN_SCALE != 0 {
            flags |= FLAG_PERPLOT_MAN_SCALE;
        }
        let mut all_plot_flags = 0;
        for p in &self.plots {
            all_plot_flags |= p.plot_flags();
        }
        if all_plot_flags != 0 {
            flags |= FLAG_PERPLOTFLAGS;
        }
        flags
    }

    pub fn show_i(&self) -> bool {
        self.flags & FLAG_SHOW_I != 0
    }
    pub fn show_v(&self) -> bool {
        self.flags & FLAG_SHOW_V != 0
    }
    pub fn show_max(&self) -> bool {
        self.flags & FLAG_MAX_OFF == 0
    }
    pub fn show_min(&self) -> bool {
        self.flags & FLAG_SHOW_MIN != 0
    }
    pub fn show_freq(&self) -> bool {
        self.flags & FLAG_SHOW_FREQ != 0
    }
    pub fn show_scale(&self) -> bool {
        self.flags & FLAG_SHOW_SCALE != 0
    }
    pub fn show_fft(&self) -> bool {
        self.flags & FLAG_SHOW_FFT != 0
    }
    pub fn show_rms(&self) -> bool {
        self.flags & FLAG_SHOW_RMS != 0
    }
    pub fn show_average(&self) -> bool {
        self.flags & FLAG_SHOW_AVG != 0
    }
    pub fn show_duty_cycle(&self) -> bool {
        self.flags & FLAG_SHOW_DUTY != 0
    }
    pub fn log_spectrum(&self) -> bool {
        self.flags & FLAG_LOG_SPECTRUM != 0
    }
    pub fn manual_scale(&self) -> bool {
        self.flags & FLAG_MAN_SCALE != 0
    }
    pub fn max_scale(&self) -> bool {
        self.flags & FLAG_MAX_SCALE != 0
    }
    pub fn plot_xy(&self) -> bool {
        self.flags & FLAG_PLOT_XY != 0
    }

    /// Set a boolean overlay and keep `flags` in sync (the file format stores
    /// these as bits, and the GUI toggles them by name).
    pub fn set_flag_bit(&mut self, bit: i32, on: bool) {
        if on {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    /// Port of `Scope.viewingWire`.
    pub fn viewing_wire(&self, elms: &[Box<dyn Elm>]) -> bool {
        self.plots.iter().any(|p| {
            p.elm
                .and_then(|e| elms.get(e))
                .map(|e| e.is_wire())
                .unwrap_or(false)
        })
    }

    /// Port of `Scope.resetGraph`.
    pub fn reset_graph(&mut self) {
        for p in self.plots.iter_mut() {
            if p.scope_point_count > 0 {
                p.min_values = vec![0.0; p.scope_point_count];
                p.max_values = vec![0.0; p.scope_point_count];
                p.ptr = 0;
            }
        }
    }

    /// Port of `Scope.timeStep`.
    pub fn time_step(&mut self, elms: &[Box<dyn Elm>], t: f64, max_time_step: f64) {
        for p in self.plots.iter_mut() {
            p.time_step(elms, t, max_time_step);
        }
    }

    /// Recompute buffer sizes after the scope's pixel geometry changes.
    ///
    /// `scope_point_count` must be the smallest power of two at least as large
    /// as the plot width, so the ring-buffer masking in [`ScopePlot::time_step`]
    /// works.
    pub fn resize(&mut self, point_count: usize, speed: i32, t: f64) {
        let spc = point_count.max(1).next_power_of_two();
        self.scope_point_count = spc;
        for (i, p) in self.plots.iter_mut().enumerate() {
            p.reset(spc, speed, t, i == 0);
            p.assign_color(i, false);
        }
    }

    /// Give the scope the pixel geometry the GUI laid out, in the GUI's
    /// coordinate space.
    ///
    /// Only the width matters to the core: the ring buffer is sized from it, so
    /// a width change resizes (and therefore clears) the buffers. Height and
    /// origin are kept because the GUI's own layout and hit-testing read them
    /// back, and because a headless run may never report a width at all.
    pub fn set_rect(&mut self, x: i32, y: i32, w: i32, h: i32, t: f64) {
        let w = w.max(0);
        let width_changed = self.rect.width != w;
        self.rect = Rect::new(x, y, w, h);
        if width_changed {
            self.resize(w as usize, self.speed, t);
        }
    }

    /// Change the timebase, measured in simulation timesteps per pixel.
    ///
    /// The original's `Scope.setSpeed` clamped to `1..=1024` and reset the
    /// graph. The clamp matters: a timebase of zero or less makes
    /// `ScopePlot::time_step`'s sampling condition hold on *every* timestep, so
    /// the ring advances once per timestep and the trace becomes meaningless
    /// (and, at 1024, a very long run would be needed to fill even one sample).
    pub fn set_speed(&mut self, speed: i32, t: f64) {
        let speed = speed.clamp(1, 1024);
        if self.speed == speed {
            return;
        }
        self.speed = speed;
        let spc = self.scope_point_count.max(1).next_power_of_two();
        self.resize(spc, speed, t);
    }

    /// The width in ring-buffer samples a GUI should draw, capped at the ring.
    pub fn visible_sample_count(&self) -> usize {
        let w = self.rect.width.max(0) as usize;
        if w == 0 {
            return self.scope_point_count;
        }
        w.min(self.scope_point_count)
    }

    /// The columns the visible window covers, as `(first_column, width)`.
    ///
    /// The original's `ScopePlot.startIndex(w)` returns `ptr + scopePointCount
    /// - w` and every one of its statistics walks `w = rect.width` columns from
    /// there, i.e. the columns *before* the write pointer: `ptr` itself holds
    /// the sample interval that is still being accumulated. Column `i` of the
    /// window is `(first + i) & (scope_point_count - 1)`.
    ///
    /// The width is capped at the ring by [`Scope::visible_sample_count`], and
    /// a scope whose GUI has not reported a layout at all reports the whole
    /// ring — the same convention `plot_window` and the front ends use.
    fn window_columns(&self, p: &ScopePlot) -> (usize, usize) {
        let w = self.visible_sample_count().min(p.scope_point_count);
        (p.ptr + p.scope_point_count - w, w)
    }

    /// The visible window's bounds for one plot — the window walk shared by the
    /// original's `calcMaxAndMin` (for the `Max=`/`Min=` overlay and as the
    /// mid-point the waveform statistics switch around) and `calcPlotScale`
    /// (the auto range).
    ///
    /// The original aggregated over every visible plot of the same unit class;
    /// `stats` is per plot, so this reads the one plot's own window. For the
    /// single-plot scope both are the same numbers.
    fn window_bounds(&self, plot_index: usize) -> Option<(f64, f64)> {
        let p = self.plots.get(plot_index)?;
        if p.scope_point_count == 0
            || p.min_values.len() != p.scope_point_count
            || p.max_values.len() != p.scope_point_count
        {
            return None;
        }
        let mask = p.scope_point_count - 1;
        let (first, w) = self.window_columns(p);
        let mut max = f64::NEG_INFINITY;
        let mut min = f64::INFINITY;
        for i in 0..w {
            let t = (first + i) & mask;
            if p.max_values[t] > max {
                max = p.max_values[t];
            }
            if p.min_values[t] < min {
                min = p.min_values[t];
            }
        }
        if w == 0 {
            return None;
        }
        Some((max, min))
    }

    /// Statistics over the scope's **visible window**, ported from the
    /// original's `calcMaxAndMin`, `drawAverage`, `drawRMS`, `drawDutyCycle`
    /// and `drawFrequency`.
    ///
    /// The window is the `rect.width` columns ending one before the write
    /// pointer (see [`Scope::window_columns`]), not the whole ring. That is not
    /// cosmetic: columns outside the window are samples the user cannot see,
    /// and a slot that has never been written holds `0.0`, indistinguishable
    /// from a real 0 V sample. Averaging the whole ring dragged every statistic
    /// toward zero on a scope that had just been reset, and let stale samples
    /// dictate the auto range.
    ///
    /// `max`/`min` are the window's bounds (`calcMaxAndMin`). `average`, `rms`
    /// and `duty_cycle` come from the original's polarity state machine
    /// (`drawAverage`/`drawRMS`/`drawDutyCycle`): leading zero columns are
    /// skipped, the first half cycle is discarded, and the quantity is measured
    /// over the last complete cycle the window holds. `frequency` is
    /// `1/(period * max_time_step * speed)` from `drawFrequency`, with its
    /// gates: periods of at least 12 columns, the first period discarded, one
    /// period at least, and a period standard deviation of at most 2 columns.
    ///
    /// A quantity the original could not compute in the current window — no
    /// complete cycle for the average/RMS/duty cycle, no measurable period for
    /// the frequency — is returned as `0.0`. The original drew nothing in that
    /// case, and a guess would be worse than a blank.
    pub fn stats(&self, plot_index: usize, max_time_step: f64) -> Option<PlotStats> {
        let (max, min) = self.window_bounds(plot_index)?;
        let p = self.plots.get(plot_index)?;
        let (first, w) = self.window_columns(p);
        // `drawRMS`, `drawAverage` and `drawDutyCycle` all switch polarity
        // around the mid-point of the window's bounds.
        let mid = (max + min) / 2.0;
        // `drawAverage` accumulates `m`; `drawRMS` the same loop accumulating
        // `m*m` and taking the square root of the result.
        let average = cycle_mean(p, first, w, mid, false).unwrap_or(0.0);
        let rms = cycle_mean(p, first, w, mid, true)
            .map(|m| m.sqrt())
            .unwrap_or(0.0);
        Some(PlotStats {
            max,
            min,
            average,
            rms,
            duty_cycle: cycle_duty(p, first, w, mid).unwrap_or(0.0),
            frequency: window_frequency(p, first, w, max_time_step).unwrap_or(0.0),
        })
    }

    /// The auto-range step the original ran on every painted frame, from
    /// `Scope.draw`.
    ///
    /// The original grew `scale` in powers of two while it drew that frame's
    /// plot and then halved it, once per frame, for every unit that had a plot
    /// (`calcPlotScale` plus the `reduceRange` loop). Without it the scale only
    /// ever grows, so a signal smaller than the scale the file carries — or one
    /// that decays — draws as a flat line at the middle of the panel.
    ///
    /// Decaying first and growing second reaches the same steady state as the
    /// original (the scale settles on the smallest power-of-two multiple of the
    /// window's peak that fits) while guaranteeing the scale is never left
    /// below that peak, so a rising trace cannot be clipped. `maxScale` pins
    /// the scale to the peak instead, and manual scale is left alone.
    ///
    /// The peak comes from the *visible window* (`calcPlotScale` walks the same
    /// columns as the rest of the overlay), so samples the user cannot see —
    /// including the never-written slots of a scope that was just added —
    /// cannot dictate the range.
    pub fn advance_auto_scale(&mut self) {
        if self.manual_scale() || self.plots.is_empty() {
            return;
        }
        // The original only decayed once the ring held a few samples.
        let decay = self.plots[0].ptr > 5;
        let mut live = [false; UNITS_COUNT];
        for p in &self.plots {
            if let Some(u) = live.get_mut(p.units.max(0) as usize) {
                *u = true;
            }
        }
        for (u, has_plot) in live.iter().enumerate() {
            if !has_plot {
                continue;
            }
            if decay && self.scale[u] > 1e-4 {
                self.scale[u] /= 2.0;
            }
        }
        let max_scale = self.max_scale();
        for i in 0..self.plots.len() {
            let u = self.plots[i].units.max(0) as usize;
            if u >= UNITS_COUNT {
                continue;
            }
            let Some((max, min)) = self.window_bounds(i) else {
                continue;
            };
            // `calcPlotScale` reads only the window's bounds, so the
            // cycle-gated quantities — which need a timestep this call does not
            // have — are left at the "not available" value.
            let stats = PlotStats {
                max,
                min,
                average: 0.0,
                rms: 0.0,
                duty_cycle: 0.0,
                frequency: 0.0,
            };
            calc_plot_scale(&stats, &mut self.scale[u], max_scale);
        }
    }

    pub fn dump(&self, elms: &[Box<dyn Elm>]) -> Option<String> {
        let plot0 = self.plots.first()?;
        let elm = plot0.elm?;
        let _ = elms;
        let flags = self.get_flags();
        let mut x = format!(
            "o {} {} {} {} {} {} {} {}",
            elm,
            plot0.scope_plot_speed,
            plot0.value,
            export_as_dec_or_hex(flags, FLAG_PERPLOTFLAGS),
            self.scale[UNITS_V as usize],
            self.scale[UNITS_A as usize],
            self.position,
            self.plots.len(),
        );
        // The first plot's scale, when its units are not V or A, is written
        // inside the loop below — the original did the same, and `undump`
        // reads it before the loop, which lands on the same token.
        for (i, p) in self.plots.iter().enumerate() {
            if flags & FLAG_PERPLOTFLAGS != 0 {
                x += &format!(" {:x}", p.plot_flags());
            }
            if i > 0 {
                x += &format!(" {} {}", p.elm.unwrap_or(0), p.value);
            }
            if p.units > UNITS_A {
                x += &format!(" {}", self.scale[p.units as usize]);
            }
            if self.manual_scale() {
                x += &format!(" {} {}", p.man_scale, p.man_v_position);
            }
        }
        if let Some(t) = &self.text {
            x += &format!(" {}", crate::models::escape(t));
        }
        Some(x)
    }

    /// Port of `Scope.undump`, modern formats only.
    ///
    /// Legacy pre-2.x dumps (no `FLAG_PLOTS`) are accepted but reduced to a
    /// single plot; the original carried two extra parse paths for them.
    ///
    /// `elms` is needed because the plot units come from the referenced
    /// element, and because the old `VAL_POWER` code is ambiguous for
    /// transistors (where the same value means base current).
    pub fn undump(
        &mut self,
        toks: &mut crate::parse::Tokens,
        elms: &[Box<dyn Elm>],
    ) -> Result<(), crate::models::UndumpError> {
        let e: i32 = toks.next_i32().ok_or(crate::models::UndumpError)?;
        if e == -1 {
            return Ok(());
        }
        let elm = e as ElmRef;
        self.elm = Some(elm);
        self.speed = toks.next_i32().ok_or(crate::models::UndumpError)?;
        let mut value = toks.next_i32().ok_or(crate::models::UndumpError)?;

        // Old dumps used VAL_POWER_OLD for power, which is only ambiguous for
        // transistors (where the same code means base current).
        let is_transistor = elms
            .get(elm)
            .map(|ce| crate::elm::is_a(ce.kind(), crate::elm::ElmKind::Transistor))
            .unwrap_or(false);
        if !is_transistor && value == VAL_POWER_OLD {
            value = VAL_POWER;
        }

        let flags = toks.next_dec_or_hex().ok_or(crate::models::UndumpError)?;
        self.scale[UNITS_V as usize] = toks.next_f64().ok_or(crate::models::UndumpError)?;
        self.scale[UNITS_A as usize] = toks.next_f64().ok_or(crate::models::UndumpError)?;
        if self.scale[UNITS_V as usize] == 0.0 {
            self.scale[UNITS_V as usize] = 0.5;
        }
        if self.scale[UNITS_A as usize] == 0.0 {
            self.scale[UNITS_A as usize] = 1.0;
        }
        self.scale_x = self.scale[UNITS_V as usize];
        self.scale_y = self.scale[UNITS_A as usize];
        self.scale[UNITS_OHMS as usize] = self.scale[UNITS_V as usize];
        self.scale[UNITS_W as usize] = self.scale[UNITS_V as usize];
        self.text = None;
        self.plots.clear();

        if flags & FLAG_PLOTS == 0 {
            // Legacy layout: position, optional y element, optional i value.
            self.position = toks.next_i32().unwrap_or(0);
            if flags & FLAG_YELM != 0 {
                let ye = toks.next_i32().unwrap_or(-1);
                self.y_elm = if ye >= 0 { Some(ye as ElmRef) } else { None };
            }
            if flags & FLAG_IVALUE != 0 {
                let _ = toks.next_i32();
            }
            let mut text = String::new();
            while let Some(t) = toks.next() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&t);
            }
            if !text.is_empty() {
                self.text = Some(crate::models::unescape(&text));
            }
            // The plot's unit class comes from the referenced element, exactly
            // as `setValues` -> `addValue` derived it.
            let units = elms
                .get(elm)
                .map(|ce| ce.get_scope_units(value))
                .unwrap_or(UNITS_V);
            let mut p = ScopePlot::with_value(Some(elm), units, value, 1.0);
            p.man_scale_set = false;
            self.plots.push(p);
            self.plot_2d = flags & FLAG_PLOT2D != 0;
            self.flags = flags;
            self.adopt_dumped_speed();
            return Ok(());
        }

        self.position = toks.next_i32().unwrap_or(0);
        let sz = toks.next_i32().unwrap_or(1).max(1) as usize;
        let has_plot_flags = flags & FLAG_PERPLOTFLAGS != 0;

        // Units of the first plot; only non-V/A units are dumped here.
        let mut u = elms
            .get(elm)
            .map(|ce| ce.get_scope_units(value))
            .unwrap_or(UNITS_V);
        if u > UNITS_A {
            self.scale[u as usize] = toks.next_f64().unwrap_or(0.5);
        }
        let mut p0 = ScopePlot::with_value(Some(elm), u, value, 1.0);
        p0.man_scale_set = false;
        self.plots.push(p0);

        let mut plot_flags = 0;
        for i in 0..sz {
            if has_plot_flags {
                plot_flags = toks.next_hex_i32().unwrap_or(0);
            }
            if i != 0 {
                let ne = toks.next_i32().unwrap_or(0) as ElmRef;
                let val = toks.next_i32().unwrap_or(0);
                u = elms
                    .get(ne)
                    .map(|ce| ce.get_scope_units(val))
                    .unwrap_or(UNITS_V);
                if u > UNITS_A {
                    self.scale[u as usize] = toks.next_f64().unwrap_or(0.5);
                }
                self.plots.push(ScopePlot::with_value(Some(ne), u, val, 1.0));
            }
            if let Some(p) = self.plots.get_mut(i) {
                p.ac_coupled = plot_flags & PLOT_FLAG_AC != 0;
                if flags & FLAG_PERPLOT_MAN_SCALE != 0 {
                    p.man_scale_set = true;
                    p.man_scale = toks.next_f64().unwrap_or(1.0);
                    p.man_v_position = toks.next_i32().unwrap_or(0);
                }
            }
        }
        let mut text = String::new();
        while let Some(t) = toks.next() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&t);
        }
        if !text.is_empty() {
            self.text = Some(crate::models::unescape(&text));
        }
        self.plot_2d = flags & FLAG_PLOT2D != 0;
        self.flags = flags;
        self.adopt_dumped_speed();
        Ok(())
    }

    /// Give every plot the timebase the file recorded.
    ///
    /// `Scope.undump` reads the speed into the scope and then builds its plots
    /// through `setValue`/`setValues`, which end in `resetGraph` ->
    /// `ScopePlot.reset(scopePointCount, speed, full)`. That call is what copies
    /// the speed onto the plots; the port built them directly, so they kept the
    /// zero from `ScopePlot`'s constructor and `time_step`'s sampling condition
    /// (`t - lastUpdateTime >= maxTimeStep * scopePlotSpeed`) held on every
    /// timestep — the ring buffer advanced once per sample instead of once per
    /// scope pixel, and `dump` wrote the zero back out.
    ///
    /// The load happens at t = 0 (a circuit read resets the clock), which is the
    /// instant `resetGraph` would have stamped on the plots, so the ring starts
    /// empty and the first sample lands on the first timestep.
    fn adopt_dumped_speed(&mut self) {
        for p in self.plots.iter_mut() {
            // A plot's ring-buffer masking needs its own count; `reset` rewrites
            // the buffers, so hand it the count the plot already has. At least
            // one keeps `ac_alpha` finite if a caller ever zeroed it.
            let spc = p.scope_point_count.max(1);
            p.reset(spc, self.speed, 0.0, true);
        }
    }
}

impl Default for Scope {
    fn default() -> Self {
        Scope::new()
    }
}

/// Aggregate statistics shown in the scope's info overlay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlotStats {
    pub max: f64,
    pub min: f64,
    /// Mean over the last complete cycle, or 0.0 when the visible window does
    /// not hold one.
    pub average: f64,
    pub rms: f64,
    /// Fraction of the period the signal spends high, or 0.0 when the visible
    /// window does not hold a cycle.
    pub duty_cycle: f64,
    /// Hz, or 0.0 when the visible window does not hold a measurable period.
    pub frequency: f64,
}

/// The head of the original's `drawRMS`, `drawAverage` and `drawDutyCycle`:
/// skip the leading zero columns and report the polarity of the first column
/// that is not zero, together with the index the analysis starts at.
///
/// Those zeros are slots the scope has not written yet (a freshly added or
/// reset scope), and skipping them is what keeps them out of the statistics.
/// When the window is all zeros the index ends up at `w`, so the walk that
/// follows does nothing at all.
fn skip_leading_zeros(p: &ScopePlot, first: usize, w: usize, mid: f64) -> (i32, usize) {
    let mask = p.scope_point_count - 1;
    let mut state = -1;
    let mut i = 0;
    while i < w {
        let v = p.max_values[(first + i) & mask];
        if v != 0.0 {
            if v > mid {
                state = 1;
            }
            break;
        }
        i += 1;
    }
    (state, i)
}

/// The cycle walk `drawAverage` and `drawRMS` share — the two differ only in
/// what they accumulate (`m` against `m*m`).
///
/// `state` is the signal's polarity, `first_state` the polarity the first
/// complete cycle starts from, and `wave_count` the number of completed cycles.
/// The mean is reset when the first cycle completes, so the returned value
/// covers exactly the last whole cycle in the window. `None` means the window
/// held fewer than two completed cycles: the original drew nothing then.
fn cycle_mean(p: &ScopePlot, first: usize, w: usize, mid: f64, square: bool) -> Option<f64> {
    let mask = p.scope_point_count - 1;
    let (mut state, mut i) = skip_leading_zeros(p, first, w, mid);
    // The original also re-assigns `firstState = state` when the first cycle
    // completes, which cannot change it: that branch is only reached when the
    // two are already equal.
    let first_state = -state;
    let mut start = i;
    let mut end = 0;
    let mut wave_count = 0;
    let mut total = 0.0;
    let mut cycle_total = 0.0;
    while i < w {
        let t = (first + i) & mask;
        let (lo, hi) = (p.min_values[t], p.max_values[t]);
        // Switching polarity: a column counts only once it lies entirely on the
        // other side of the mid-point.
        let switched = if state == 1 { hi < mid } else { lo > mid };
        if switched {
            state = -state;
            if first_state == state {
                if wave_count == 0 {
                    start = i;
                    total = 0.0;
                }
                wave_count += 1;
                end = i;
                cycle_total = total;
            }
        }
        if wave_count > 0 {
            let m = (lo + hi) / 2.0;
            total += if square { m * m } else { m };
        }
        i += 1;
    }
    if wave_count > 1 && end > start {
        Some(cycle_total / (end - start) as f64)
    } else {
        None
    }
}

/// `drawDutyCycle`: the high time of the last complete cycle, as a fraction of
/// that cycle (`0.25` for a 25% square wave).
///
/// The original's `firstState` is pinned to 1 rather than taken from the
/// signal, and the duty length is measured from the falling edge of the
/// previous cycle to the rising edge before it — which is why the two lengths
/// it divides are recorded a cycle apart. `None` when the window held fewer
/// than two completed cycles.
fn cycle_duty(p: &ScopePlot, first: usize, w: usize, mid: f64) -> Option<f64> {
    let mask = p.scope_point_count - 1;
    let (mut state, mut i) = skip_leading_zeros(p, first, w, mid);
    let first_state = 1;
    let mut start = i;
    let mut end = 0usize;
    let mut wave_count = 0;
    let mut duty_len = 0i64;
    let mut middle = 0i64;
    while i < w {
        let t = (first + i) & mask;
        let switched = if state == 1 {
            p.max_values[t] < mid
        } else {
            p.min_values[t] > mid
        };
        if switched {
            state = -state;
            if first_state == state {
                if wave_count == 0 {
                    start = i;
                    end = i;
                } else {
                    end = start;
                    start = i;
                    duty_len = end as i64 - middle;
                }
                wave_count += 1;
            } else {
                middle = i as i64;
            }
        }
        i += 1;
    }
    // Both differences are negative for a signal that is high first, so their
    // ratio is the high time over the period, as in the original.
    if wave_count > 1 && end != start {
        Some(duty_len as f64 / (end as i64 - start as i64) as f64)
    } else {
        None
    }
}

/// `drawFrequency` over the visible window: how often the signal rises through
/// a threshold derived from the window's mean, in Hz.
///
/// `None` when the original would not have shown a frequency at all: fewer than
/// two detected periods (the first one is discarded because it may be cut short
/// by the edge of the window), a period shorter than 12 columns (which cannot
/// be resolved), or period lengths that vary by more than 2 columns — a noisier
/// waveform has no single frequency to report.
///
/// The sampling interval is `max_time_step * scope_plot_speed`, so the period
/// in columns converts to seconds through those two numbers. (The original read
/// the scope's `speed`; the plot copies it, and a per-plot rate is what the
/// sampling loop actually used.)
fn window_frequency(p: &ScopePlot, first: usize, w: usize, max_time_step: f64) -> Option<f64> {
    let mask = p.scope_point_count - 1;
    // The baseline is the mean of the whole window — zeros included, as in the
    // original, which does not skip them here.
    let mut avg = 0.0;
    for i in 0..w {
        let t = (first + i) & mask;
        avg += p.min_values[t] + p.max_values[t];
    }
    avg /= w as f64 * 2.0;
    let thresh = avg * 0.05;
    let mut state = 0;
    let mut last_rise = 0;
    let mut period_sum = 0.0;
    let mut period_sq_sum = 0.0;
    // -1 until a period has been recorded: the first one is skipped.
    let mut period_count: i32 = -1;
    for i in 0..w {
        let t = (first + i) & mask;
        let q = p.max_values[t] - avg;
        let was = state;
        if q < thresh {
            state = 1;
        } else if q > -thresh {
            state = 2;
        }
        if state == 2 && was == 1 {
            let period = (i - last_rise) as f64;
            last_rise = i;
            // Short periods cannot be counted properly.
            if period < 12.0 {
                continue;
            }
            if period_count >= 0 {
                period_sum += period;
                period_sq_sum += period * period;
            }
            period_count += 1;
        }
    }
    if period_count < 1 {
        return None;
    }
    let period = period_sum / period_count as f64;
    let period_sq = period_sq_sum / period_count as f64;
    // Rounding can leave the variance a hair below zero, which `sqrt` would
    // turn into NaN; clamping only changes that case, where the original's
    // comparison against the gate is false anyway.
    let std_dev = (period_sq - period * period).max(0.0).sqrt();
    if std_dev > 2.0 {
        return None;
    }
    let hz = 1.0 / (period * max_time_step * p.scope_plot_speed as f64);
    // A zero timestep or timebase leaves no frequency to report.
    if hz.is_finite() {
        Some(hz)
    } else {
        None
    }
}

/// The original writes flags in decimal unless the flag value reaches the
/// threshold, in which case it uses hex with an `x` prefix (see
/// `Scope.importDecOrHex`, which reads it back).
pub fn export_as_dec_or_hex(v: i32, thresh: i32) -> String {
    if v >= thresh {
        format!("x{v:x}")
    } else {
        v.to_string()
    }
}

/// Snapshot of a plot's visible samples, for a GUI to render.
pub fn plot_window(p: &ScopePlot, out_min: &mut Vec<f64>, out_max: &mut Vec<f64>) {
    out_min.clear();
    out_max.clear();
    if p.scope_point_count == 0 {
        return;
    }
    for i in 0..p.scope_point_count {
        let t = (p.ptr + 1 + i) & (p.scope_point_count - 1);
        out_min.push(p.min_values[t]);
        out_max.push(p.max_values[t]);
    }
}

/// Grid divisions the original used for horizontal scale snapping.
pub const GRID_MULTA: [f64; 3] = [2.0, 2.5, 2.0];

/// `Scope.calcPlotScale`: grow `scale` in powers of two until the window's peak
/// fits. With "max scale" on, the scale is pinned to that peak instead, which is
/// what the original did by resetting it to `1e-4` first and taking the maximum.
///
/// The peak is `max(max, -min)`, i.e. the largest absolute value in the window,
/// not its peak-to-peak range.
pub fn calc_plot_scale(stats: &PlotStats, scale: &mut f64, max_scale: bool) {
    let peak = stats.max.max(-stats.min).max(0.0);
    if !peak.is_finite() {
        return;
    }
    if max_scale {
        *scale = peak.max(1e-4);
        return;
    }
    if !scale.is_finite() || *scale <= 1e-4 {
        *scale = 1e-4;
    }
    // Bounded so that pathological data cannot hang the frame loop.
    let mut guard = 0;
    while peak > *scale && guard < 200 {
        *scale *= 2.0;
        guard += 1;
    }
}

/// For a value selector, the unit class and a sensible default scale.
pub fn units_for_value(v: i32) -> i32 {
    match v {
        // VAL_IE is the same value as VAL_CURRENT, hence only one arm.
        VAL_CURRENT | VAL_IB | VAL_IC => UNITS_A,
        VAL_POWER => UNITS_W,
        _ => UNITS_V,
    }
}

/// Convenience for a GUI hit-test on the scope's settings wheel.
pub fn settings_wheel_center(rect: &Rect) -> Point {
    Point::new(rect.x + 18, rect.y + rect.height - 18)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_of_a_constant_is_dc_only() {
        let fft = Fft::new(16);
        let mut real = vec![1.0; 16];
        let mut imag = vec![0.0; 16];
        fft.fft(&mut real, &mut imag);
        assert!((fft.magnitude(real[0], imag[0]) - 1.0).abs() < 1e-9);
        assert!(fft.magnitude(real[1], imag[1]) < 1e-9);
    }

    #[test]
    fn fft_finds_a_sine_bin() {
        let n = 64;
        let fft = Fft::new(n);
        let mut real: Vec<f64> = (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * 4.0 * i as f64 / n as f64).sin())
            .collect();
        let mut imag = vec![0.0; n];
        fft.fft(&mut real, &mut imag);
        let peak = (1..n / 2)
            .max_by(|a, b| {
                fft.magnitude(real[*a], imag[*a])
                    .partial_cmp(&fft.magnitude(real[*b], imag[*b]))
                    .unwrap()
            })
            .unwrap();
        assert_eq!(peak, 4);
    }

    #[test]
    fn flags_round_trip() {
        let mut s = Scope::new();
        s.set_flag_bit(FLAG_SHOW_RMS, true);
        assert!(s.show_rms());
        s.set_flag_bit(FLAG_SHOW_RMS, false);
        assert!(!s.show_rms());
    }

    #[test]
    fn export_switches_to_hex_at_the_threshold() {
        // Below the threshold the value stays decimal; at or above it the
        // original prefixes the hex form with 'x' (see importDecOrHex).
        assert_eq!(export_as_dec_or_hex(255, FLAG_PERPLOTFLAGS), "255");
        assert_eq!(export_as_dec_or_hex(FLAG_PERPLOTFLAGS, FLAG_PERPLOTFLAGS), "x40000");
    }

    use crate::elm::sources::{RailElm, WF_AC};

    /// The tokens of a modern-format scope line, without the leading `o` that
    /// the parser consumes before handing the rest to `undump`:
    /// `<elm> <speed> <value> <flags> <scaleV> <scaleA> <position> <plots>`,
    /// plus `ne value` for each further plot.
    const DUMPED_SCOPE: &str = "0 8 0 4096 0.5 1 0 2 0 1";

    #[test]
    fn undump_gives_every_plot_the_dumped_speed() {
        let mut s = Scope::new();
        let mut toks = crate::parse::Tokens::new(DUMPED_SCOPE);
        s.undump(&mut toks, &[]).expect("scope line parses");
        assert_eq!(s.plots.len(), 2);
        assert_eq!(s.speed, 8, "the scope keeps the dumped speed");
        for (i, p) in s.plots.iter().enumerate() {
            assert_eq!(
                p.scope_plot_speed, 8,
                "plot {i} must sample at the recorded speed, not every timestep"
            );
            assert!(
                p.scope_point_count >= 1 && p.scope_point_count.is_power_of_two(),
                "plot {i} has {} points, which the ring-buffer mask cannot use",
                p.scope_point_count
            );
        }
        // The speed also has to survive the next save, or a reload would lose it.
        let line = s.dump(&[]).expect("scope dumps");
        assert!(line.starts_with("o 0 8 0"), "{line}");
    }

    #[test]
    fn a_loaded_scope_samples_once_per_pixel_interval() {
        const MAX_TS: f64 = 5e-6;
        /// 781.25 Hz has a 1.28 ms period: exactly 256 timesteps of 5 µs.
        const FREQ: f64 = 781.25;
        const SPEED: i32 = 4;

        let mut rail: Box<dyn Elm> = Box::new(RailElm::new(0, 0, WF_AC));
        rail.alloc_nodes();

        let mut p = ScopePlot::with_value(Some(0), UNITS_V, VAL_VOLTAGE, 1.0);
        p.reset(128, SPEED, 0.0, true);

        let mut sampled: Vec<(usize, f64)> = Vec::new();
        for i in 0..100 {
            let t = i as f64 * MAX_TS;
            rail.base_mut().volts[0] = (2.0 * std::f64::consts::PI * FREQ * t).sin();
            let before = p.ptr;
            p.time_step(std::slice::from_ref(&rail), t, MAX_TS);
            if p.ptr != before {
                sampled.push((p.ptr, p.min_values[p.ptr]));
            }
        }

        // The ring advances when `t - lastUpdateTime >= maxTimeStep * speed`.
        // With `speed = 4` that interval is 20 µs, i.e. four timesteps, so the
        // condition first holds at timestep 4 and roughly every four after that:
        // 100 / 4 = 24 samples, landing on ptr 1 through 24 (the first advance
        // moves ptr from 0 to 1).
        assert_eq!(sampled.len(), 24, "one sample per four timesteps");
        assert_eq!(
            sampled.iter().map(|s| s.0).collect::<Vec<_>>(),
            (1..=24).collect::<Vec<_>>(),
            "the ring buffer must advance one slot per sample"
        );
        // Each sample holds the input at the instant it was taken: the sine at
        // timestep 4k for the k-th sample. The comparison below is on the
        // *accumulated* `lastUpdateTime`, which is why `ScopePlot.timeStep` in
        // the original (and here) may store a sample one timestep off the ideal
        // grid once rounding has built up — so the assertion allows that one
        // step of slack, and 64 samples fall in each period of the sine.
        for (k, (_, got)) in sampled.iter().enumerate() {
            let nominal = 4 * (k + 1);
            let matched = (-1..=1).any(|d| {
                let j = (nominal as i64 + d).max(0) as f64;
                let want =
                    (2.0 * std::f64::consts::PI * FREQ * j * MAX_TS).sin();
                (got - want).abs() < 1e-12
            });
            assert!(
                matched,
                "sample {k} = {got} is not the sine at timestep {nominal} ± 1"
            );
        }
        // A real waveform, not a single repeated reading.
        let mut distinct = sampled.iter().map(|s| s.1).collect::<Vec<_>>();
        distinct.sort_by(|a, b| a.partial_cmp(b).unwrap());
        distinct.dedup();
        assert!(
            distinct.len() >= 20,
            "only {} distinct samples in a 781.25 Hz sine",
            distinct.len()
        );
    }

    fn scope_with_plot() -> Scope {
        let mut s = Scope::new();
        s.plots
            .push(ScopePlot::with_value(Some(0), UNITS_V, VAL_VOLTAGE, 1.0));
        s
    }

    #[test]
    fn set_rect_sizes_the_ring_to_cover_the_width() {
        let mut s = scope_with_plot();
        for w in [1, 100, 128, 129, 700, 1024, 1025] {
            s.set_rect(3, 4, w, 90, 0.0);
            assert!(s.scope_point_count.is_power_of_two(), "w={w}");
            // A ring smaller than the width would leave the left edge of the
            // trace reading samples the scope never collected.
            assert_eq!(
                s.scope_point_count,
                (w as usize).next_power_of_two(),
                "w={w}"
            );
            assert_eq!(s.rect.x, 3);
            assert_eq!(s.rect.y, 4);
            assert_eq!(s.rect.height, 90);
            for p in &s.plots {
                assert_eq!(p.scope_point_count, s.scope_point_count);
                assert_eq!(p.min_values.len(), s.scope_point_count);
                assert_eq!(p.max_values.len(), s.scope_point_count);
            }
        }
    }

    #[test]
    fn set_rect_with_no_width_keeps_a_usable_ring() {
        // A headless run never reports a width; the ring must still be a power
        // of two so `time_step`'s masking works.
        let mut s = scope_with_plot();
        s.set_rect(0, 0, 0, 0, 0.0);
        assert!(s.scope_point_count.is_power_of_two());
        assert!(s.scope_point_count >= 1);
        assert_eq!(s.visible_sample_count(), s.scope_point_count);
    }

    #[test]
    fn set_rect_leaves_the_ring_alone_when_the_width_does_not_change() {
        let mut s = scope_with_plot();
        s.set_rect(0, 0, 200, 100, 0.0);
        s.plots[0].min_values[5] = 1.25;
        s.plots[0].ptr = 5;
        // A height change (a column resize, a stacked scope) must not clear the
        // samples: only the width feeds the ring size.
        s.set_rect(0, 0, 200, 50, 0.0);
        assert_eq!(s.scope_point_count, 256);
        assert_eq!(s.plots[0].ptr, 5);
        assert_eq!(s.plots[0].min_values[5], 1.25);
    }

    #[test]
    fn visible_sample_count_never_exceeds_the_ring() {
        let mut s = scope_with_plot();
        // Before the GUI has laid the scope out there is no width, so a GUI
        // should draw the whole ring rather than nothing.
        assert_eq!(s.visible_sample_count(), s.scope_point_count);
        s.set_rect(0, 0, 700, 100, 0.0);
        assert_eq!(s.visible_sample_count(), 700);
        assert_eq!(s.scope_point_count, 1024);
    }

    #[test]
    fn set_speed_propagates_to_the_plots_and_clamps() {
        let mut s = scope_with_plot();
        s.set_rect(0, 0, 400, 100, 0.0);
        s.set_speed(64, 0.0);
        assert_eq!(s.speed, 64);
        assert_eq!(s.plots[0].scope_plot_speed, 64);
        // The ring size survives a timebase change; only the sampling interval
        // moves.
        assert_eq!(s.scope_point_count, 512);
        // Zero would make the sampling condition true on every timestep.
        s.set_speed(0, 0.0);
        assert_eq!(s.speed, 1);
        assert_eq!(s.plots[0].scope_plot_speed, 1);
        s.set_speed(5000, 0.0);
        assert_eq!(s.speed, 1024);
        assert_eq!(s.plots[0].scope_plot_speed, 1024);
    }

    #[test]
    fn a_speed_change_lets_the_plots_sample_at_the_new_interval() {
        const MAX_TS: f64 = 5e-6;
        let mut rail: Box<dyn Elm> = Box::new(RailElm::new(0, 0, WF_AC));
        rail.alloc_nodes();
        rail.base_mut().volts[0] = 1.0;

        let mut s = scope_with_plot();
        s.set_rect(0, 0, 64, 40, 0.0);
        s.set_speed(2, 0.0);
        s.time_step(std::slice::from_ref(&rail), MAX_TS * 0.5, MAX_TS);
        assert_eq!(s.plots[0].ptr, 0, "half an interval is not a sample");
        s.time_step(std::slice::from_ref(&rail), MAX_TS * 2.5, MAX_TS);
        assert_eq!(s.plots[0].ptr, 1, "one interval per two timesteps");

        s.set_speed(8, MAX_TS * 2.5);
        let p = &s.plots[0];
        assert_eq!(p.scope_plot_speed, 8);
        assert_eq!(p.ptr, 0, "a timebase change clears the ring");
    }

    /// Fill one plot's window with a constant `lo..hi` span, so the auto range
    /// sees a known peak.
    fn fill_window(s: &mut Scope, lo: f64, hi: f64) {
        let n = s.plots[0].scope_point_count;
        for i in 0..n {
            s.plots[0].min_values[i] = lo;
            s.plots[0].max_values[i] = hi;
        }
        s.plots[0].ptr = 7; // more samples than the decay needs
    }

    #[test]
    fn auto_scale_grows_in_powers_of_two_to_cover_the_peak() {
        // A window spanning -1..3 has a peak of 3, so 0.5 reaches 4:
        // 0.5 -> 1 -> 2 -> 4, and 4 >= 3.
        let stats = PlotStats { max: 3.0, min: -1.0, average: 0.0, rms: 0.0, duty_cycle: 0.0, frequency: 0.0 };
        let mut scale = 0.5;
        calc_plot_scale(&stats, &mut scale, false);
        assert_eq!(scale, 4.0);
        // The peak is the largest absolute value, not the peak-to-peak range:
        // a window from -5 to 0.1 needs 8, not 0.64*4.
        let stats = PlotStats { max: 0.1, min: -5.0, average: 0.0, rms: 0.0, duty_cycle: 0.0, frequency: 0.0 };
        let mut scale = 0.5;
        calc_plot_scale(&stats, &mut scale, false);
        assert_eq!(scale, 8.0);
        // "Max scale" pins the scale to the peak instead of doubling past it.
        let stats = PlotStats { max: 3.0, min: -1.0, average: 0.0, rms: 0.0, duty_cycle: 0.0, frequency: 0.0 };
        let mut scale = 0.5;
        calc_plot_scale(&stats, &mut scale, true);
        assert_eq!(scale, 3.0);
        // A flat window leaves the scale alone (and never divides by zero).
        let stats = PlotStats { max: 0.0, min: 0.0, average: 0.0, rms: 0.0, duty_cycle: 0.0, frequency: 0.0 };
        let mut scale = 5.0;
        calc_plot_scale(&stats, &mut scale, false);
        assert_eq!(scale, 5.0);
    }

    #[test]
    fn auto_scale_decays_to_fit_a_signal_below_the_scale() {
        // `Scope.draw` halved the scale each painted frame and grew it back to
        // fit. A 5 V/div scope looking at a 10 mV signal therefore settles on
        // 5/2^8 = 0.0195 V — the smallest power-of-two multiple of 5 that still
        // covers 10 mV — instead of drawing a flat line for ever.
        let mut s = scope_with_plot();
        s.set_rect(0, 0, 64, 40, 0.0);
        fill_window(&mut s, -0.01, 0.01);
        assert_eq!(s.scale[UNITS_V as usize], 0.5, "the fixture starts at the default");
        s.scale[UNITS_V as usize] = 5.0; // as `capac.txt`'s o line asks for
        for _ in 0..8 {
            s.advance_auto_scale();
        }
        assert_eq!(s.scale[UNITS_V as usize], 5.0 / 256.0);
        // It stays there: one more frame halves and the growth doubles back.
        s.advance_auto_scale();
        assert_eq!(s.scale[UNITS_V as usize], 5.0 / 256.0);
        // And it covers the peak, so the trace is drawn, not clipped.
        assert!(s.scale[UNITS_V as usize] >= 0.01);
    }

    #[test]
    fn auto_scale_keeps_up_with_a_rising_signal() {
        // A signal that grows must be followed within one frame: the decay is
        // the only thing that can shrink the scale, and the growth doubles it
        // back until the peak fits.
        let mut s = scope_with_plot();
        s.set_rect(0, 0, 64, 40, 0.0);
        s.scale[UNITS_V as usize] = 0.25;
        fill_window(&mut s, -2.0, 2.0);
        s.advance_auto_scale();
        // 0.25 -> decay 0.125 -> doubles to 0.25, 0.5, 1.0, 2.0, and 2.0 >= 2.0.
        assert_eq!(s.scale[UNITS_V as usize], 2.0);
    }

    #[test]
    fn auto_scale_is_left_alone_under_manual_scale_and_pinned_under_max_scale() {
        let mut s = scope_with_plot();
        s.set_rect(0, 0, 64, 40, 0.0);
        fill_window(&mut s, -0.01, 0.01);
        s.scale[UNITS_V as usize] = 5.0;
        s.set_flag_bit(FLAG_MAN_SCALE, true);
        for _ in 0..10 {
            s.advance_auto_scale();
        }
        assert_eq!(s.scale[UNITS_V as usize], 5.0, "manual scale is the user's");
        // "Max scale" fits the window exactly, every frame, in both directions.
        s.set_flag_bit(FLAG_MAN_SCALE, false);
        s.set_flag_bit(FLAG_MAX_SCALE, true);
        s.advance_auto_scale();
        assert_eq!(s.scale[UNITS_V as usize], 0.01);
        fill_window(&mut s, -4.0, 0.0);
        s.advance_auto_scale();
        assert_eq!(s.scale[UNITS_V as usize], 4.0);
    }

    #[test]
    fn auto_scale_waits_for_samples_before_it_decays() {
        // The original only halved the scale once the ring held a few samples,
        // so a scope that has just been added keeps the file's scale.
        let mut s = scope_with_plot();
        s.set_rect(0, 0, 64, 40, 0.0);
        fill_window(&mut s, -0.01, 0.01);
        s.plots[0].ptr = 2;
        s.scale[UNITS_V as usize] = 5.0;
        s.advance_auto_scale();
        assert_eq!(s.scale[UNITS_V as usize], 5.0);
    }

    // ---- statistics over the visible window ----------------------------

    /// Relative comparison with a clear failure message (the integration tests
    /// have this in the harness; the unit tests carry their own copy).
    #[track_caller]
    fn assert_close(actual: f64, expected: f64, rel_tol: f64, what: &str) {
        let denom = expected.abs().max(1e-30);
        let err = (actual - expected).abs() / denom;
        assert!(
            err <= rel_tol,
            "{what}: expected {expected} (rel tol {rel_tol}), got {actual} \
             (relative error {err:e})"
        );
    }

    /// Write `values` into a plot's ring one per column from `start_column` on,
    /// with min and max equal — what `ScopePlot::time_step` leaves for a column
    /// that saw a single sample.
    fn fill_columns(p: &mut ScopePlot, start_column: usize, values: &[f64]) {
        let mask = p.scope_point_count - 1;
        for (k, v) in values.iter().enumerate() {
            let t = (start_column + k) & mask;
            p.min_values[t] = *v;
            p.max_values[t] = *v;
        }
    }

    /// A scope with one 256-column ring, 200 of them visible: the window is
    /// columns `ptr - 200 .. ptr - 1`, so the 56 columns from `ptr` on are
    /// behind it. That gap is the whole point — it is where stale samples and
    /// never-written slots live.
    fn windowed_scope(speed: i32) -> Scope {
        let mut s = scope_with_plot();
        s.set_rect(0, 0, 200, 40, 0.0);
        assert_eq!(s.scope_point_count, 256);
        s.set_speed(speed, 0.0);
        s
    }

    #[test]
    fn a_sine_reports_rms_over_root_two_and_its_frequency() {
        // 60 columns per period at 4 timesteps of 5 µs per column is
        // 60 × 20 µs = 1.2 ms, i.e. 833⅓ Hz. The 200-column window holds 3⅓
        // periods: one whole cycle for the RMS and average, and the frequency
        // needs two measured periods (the first crossing only starts the
        // count).
        const MAX_TS: f64 = 5e-6;
        const PERIOD: usize = 60;
        let mut s = windowed_scope(4);
        s.plots[0].ptr = 100;
        // The window of a scope at ptr 100 is columns 156 .. 355 (mod 256), so
        // writing from column 156 puts the oldest sample at window index 0.
        let values: Vec<f64> = (0..200)
            .map(|k| (2.0 * std::f64::consts::PI * k as f64 / PERIOD as f64).sin())
            .collect();
        fill_columns(&mut s.plots[0], 156, &values);

        let st = s.stats(0, MAX_TS).expect("statistics");
        assert_close(st.max, 1.0, 1e-9, "peak");
        assert_close(st.min, -1.0, 1e-9, "trough");
        // A sine of amplitude 1 has an RMS of 1/√2 = 0.7071 and a mean of 0,
        // both over the last complete cycle (60 columns here).
        assert_close(st.rms, 1.0 / 2.0f64.sqrt(), 1e-3, "sine RMS");
        assert!(st.average.abs() < 1e-9, "sine average {}", st.average);
        assert_close(st.frequency, 1.0 / (PERIOD as f64 * MAX_TS * 4.0), 0.02, "sine frequency");
    }

    #[test]
    fn a_quarter_duty_square_wave_reports_a_quarter() {
        const MAX_TS: f64 = 5e-6;
        const PERIOD: usize = 80;
        let mut s = windowed_scope(4);
        s.plots[0].ptr = 100;
        // High for 20 of every 80 columns — 25%.
        let values: Vec<f64> = (0..200)
            .map(|k| if k % PERIOD < 20 { 1.0 } else { -1.0 })
            .collect();
        fill_columns(&mut s.plots[0], 156, &values);

        let st = s.stats(0, MAX_TS).expect("statistics");
        assert_close(st.duty_cycle, 0.25, 1e-9, "duty cycle");
        // The last whole cycle is 25% of 1 V and 75% of −1 V, so its mean is
        // 0.25 − 0.75 = −0.5; every sample has magnitude 1, so the RMS is 1.
        assert_close(st.average, -0.5, 1e-9, "average of a 25% square wave");
        assert_close(st.rms, 1.0, 1e-9, "rms of a ±1 square wave");
        // 80 columns of 20 µs is 1.6 ms, i.e. 625 Hz.
        assert_close(st.frequency, 1.0 / (PERIOD as f64 * MAX_TS * 4.0), 1e-9, "frequency");
    }

    #[test]
    fn statistics_ignore_columns_outside_the_visible_window() {
        // The ring is 256 columns but only 200 are visible. A scope keeps
        // whatever was written into the rest before the timebase moved, so it
        // must not reach the statistics — the whole-ring walk did include it.
        const MAX_TS: f64 = 5e-6;
        let mut s = windowed_scope(4);
        s.plots[0].ptr = 100;
        // Stale samples in columns 100..155, which the window does not cover.
        for i in 100..156 {
            s.plots[0].min_values[i] = -1000.0;
            s.plots[0].max_values[i] = 1000.0;
        }
        let values: Vec<f64> = (0..200)
            .map(|k| (2.0 * std::f64::consts::PI * k as f64 / 60.0).sin())
            .collect();
        fill_columns(&mut s.plots[0], 156, &values);
        // The stale columns really are populated; the assertions below would
        // hold vacuously otherwise.
        assert_eq!(s.plots[0].max_values[100], 1000.0);
        assert_eq!(s.plots[0].min_values[155], -1000.0);

        let st = s.stats(0, MAX_TS).expect("statistics");
        assert_close(st.max, 1.0, 1e-9, "max ignores the stale ring");
        assert_close(st.min, -1.0, 1e-9, "min ignores the stale ring");
        assert_close(st.rms, 1.0 / 2.0f64.sqrt(), 1e-3, "rms ignores the stale ring");
    }

    #[test]
    fn auto_scale_fits_the_visible_window_peak() {
        let mut s = windowed_scope(1);
        s.plots[0].ptr = 100;
        for i in 100..156 {
            s.plots[0].min_values[i] = -1000.0;
            s.plots[0].max_values[i] = 1000.0;
        }
        fill_columns(&mut s.plots[0], 156, &[1.0; 200]);
        s.scale[UNITS_V as usize] = 0.5;
        s.advance_auto_scale();
        // 0.5 decays to 0.25 and doubles back to 1 V — the window's peak.
        // Counting the stale ±1000 V in would have asked for 1024.
        assert_eq!(s.scale[UNITS_V as usize], 1.0);
    }

    #[test]
    fn a_freshly_reset_scope_ignores_never_written_columns() {
        // Part of the window is unwritten slots (they read 0.0, which cannot be
        // told apart from a real 0 V sample) and the rest is a 2 V-offset sine:
        // 2 + sin, 150 columns of a 62-column period, so 2.4 periods. The
        // period avoids the sample grid on purpose: were the threshold to fall
        // exactly on a sample (as it does for a 60-column period), a rounding
        // difference would drop one column from the measured cycle.
        const MAX_TS: f64 = 5e-6;
        const PERIOD: usize = 62;
        let mut s = windowed_scope(4);
        s.plots[0].ptr = 150;
        // The window is columns 206..255 (never written) and 0..149 (the
        // signal), oldest first, so the zeros are the leading ones that the
        // statistics skip.
        let values: Vec<f64> = (0..150)
            .map(|k| 2.0 + (2.0 * std::f64::consts::PI * k as f64 / PERIOD as f64).sin())
            .collect();
        fill_columns(&mut s.plots[0], 0, &values);
        assert_eq!(
            s.plots[0].max_values.iter().filter(|v| **v == 0.0).count(),
            106,
            "the rest of the ring is untouched"
        );

        let st = s.stats(0, MAX_TS).expect("statistics");
        // One whole cycle of 2 + sin averages 2 exactly (the sine cancels over
        // any whole period). Averaging the ring instead — the whole-ring walk —
        // mixes in the 106 unwritten slots and gives ≈1.24.
        assert_close(st.average, 2.0, 1e-6, "average over one cycle");
        // Its RMS is √(2² + 1²/2) = √4.5: the DC term plus the sine's variance.
        // Over the whole ring it would be √(150 × 4.5 / 256) ≈ 1.62.
        assert_close(st.rms, 4.5f64.sqrt(), 1e-6, "rms over one cycle");
        // The window's leading zeros also feed the frequency baseline, and the
        // step from a zero into the first signal column counts as a rising
        // crossing — so the period lengths here are skewed and the estimate is
        // a few percent low. The dedicated tests pin the value; this pins that
        // a partly-written window still yields one at all.
        assert!(st.frequency > 0.0, "frequency {}", st.frequency);
    }

    #[test]
    fn a_quantity_the_window_cannot_supply_comes_back_as_zero() {
        // A DC level never crosses the mid-point, so the original's state
        // machine never completes a cycle and its frequency finder never sees
        // a rise. The original drew nothing for these; this returns 0.0 rather
        // than a guess. Max and min need no cycle and stay real.
        const MAX_TS: f64 = 5e-6;
        let mut s = windowed_scope(4);
        s.plots[0].ptr = 100;
        fill_columns(&mut s.plots[0], 156, &[5.0; 200]);

        let st = s.stats(0, MAX_TS).expect("statistics");
        assert_close(st.max, 5.0, 1e-9, "max");
        assert_close(st.min, 5.0, 1e-9, "min");
        assert_eq!(st.average, 0.0, "no complete cycle to average");
        assert_eq!(st.rms, 0.0, "no complete cycle to take an RMS of");
        assert_eq!(st.duty_cycle, 0.0, "no complete cycle to measure a duty of");
        assert_eq!(st.frequency, 0.0, "no measurable period");
    }
}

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
/// Vertical divisions a manual per-division scale is expressed in, and the
/// half-height of the panel a plot's vertical position moves within. The
/// original's `Scope.manDivisions` and `Scope.V_POSITION_STEPS`.
pub const MAN_DIVISIONS: i32 = 8;

/// Pairs the X-Y ring holds.
///
/// The original kept an offscreen bitmap with a fade and re-drew it; a headless
/// core keeps a bounded history of the samples instead (see [`Scope::xy_push`]).
pub const XY_CAPACITY: usize = 8192;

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
#[derive(Clone)]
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
            // An unwritten slot holds NaN, not the original's 0.0: a real 0 V
            // sample and an empty slot must stay distinguishable, or padding
            // older than the recording draws as a fake flat line. Every
            // consumer either filters on `is_finite` or is NaN-agnostic by
            // construction (comparisons against NaN are false, and a slot only
            // leaves NaN through [`ScopePlot::time_step`], which writes both
            // edges when it initialises an empty or newly advanced column).
            min_values: vec![f64::NAN; scope_point_count],
            max_values: vec![f64::NAN; scope_point_count],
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
    ///
    /// Like the original, a timebase change throws the recorded trace away
    /// (`if (scopePlotSpeed != sp) oldSpc = 0; // throw away old data`):
    /// re-aggregating it would be destructive in the zoom-out direction (a
    /// round trip through a coarser grid leaves full-range envelopes where
    /// detail used to be), so the new grid starts empty and fills live. The
    /// one deviation: "empty" is the NaN sentinel, not the original's `0.0`,
    /// so a GUI draws blank rather than a fake flat line.
    pub fn reset(&mut self, spc: usize, sp: i32, t: f64, full: bool) {
        let old_spc = self.scope_point_count;
        self.scope_point_count = spc;
        let old_spc = if self.scope_plot_speed != sp {
            0
        } else {
            old_spc
        };
        self.scope_plot_speed = sp;
        self.ac_alpha = 1.0 - 1.0 / (1.15 * sp as f64 * spc as f64);

        let old_min = std::mem::take(&mut self.min_values);
        let old_max = std::mem::take(&mut self.max_values);
        self.min_values = vec![f64::NAN; self.scope_point_count];
        self.max_values = vec![f64::NAN; self.scope_point_count];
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
        // A NaN column holds no sample yet, and every comparison against NaN
        // is false: the first value to reach an empty column initialises it,
        // everything after that envelopes it.
        if self.min_values[self.ptr].is_nan() {
            self.min_values[self.ptr] = v;
            self.max_values[self.ptr] = v;
        } else {
            if v < self.min_values[self.ptr] {
                self.min_values[self.ptr] = v;
            }
            if v > self.max_values[self.ptr] {
                self.max_values[self.ptr] = v;
            }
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
            UNITS_A => self.color = if printable { "#A0A000" } else { "#FFFF00" }.to_string(),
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
    /// Whether the auto range has ever seen a signal below `-0.05 * scale`, in
    /// which case zero moves to the middle of the panel and stays there.
    ///
    /// The original kept this in `Scope.showNegative` and set it inside
    /// `drawPlot`; a core that cannot draw updates it in
    /// [`Scope::advance_auto_scale`], which a GUI calls once per frame.
    /// `resetGraph` clears it, as the original did.
    pub show_negative: bool,
    /// The transform [`Scope::spectrum`] reuses, rebuilt only when the ring
    /// size changes (the original kept one `FFT` and rebuilt it on a size
    /// mismatch).
    fft: Option<Fft>,
    /// Scratch buffers for the same, sized to the transform.
    fft_real: Vec<f64>,
    fft_imag: Vec<f64>,
    /// The X-Y ring: `2 * XY_CAPACITY` interleaved `(x, y)` pairs, allocated
    /// on the first push. `xy_head` is the pair index the next sample lands on
    /// and `xy_full` says whether the ring has wrapped.
    xy: Vec<f64>,
    xy_head: usize,
    xy_full: bool,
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
            show_negative: false,
            fft: None,
            fft_real: Vec::new(),
            fft_imag: Vec::new(),
            xy: Vec::new(),
            xy_head: 0,
            xy_full: false,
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
    ///
    /// The original's reset also recomputed `scopePointCount` from the current
    /// width, re-ran `calcVisiblePlots` and cleared the offscreen image (which
    /// is where the X-Y trace lived). The ring size is [`Scope::set_rect`]'s
    /// business here and visibility is computed on demand
    /// ([`Scope::visible_plots`]), so what is left to do is clear the samples,
    /// drop `showNegative`, and empty the X-Y ring — the last of which is the
    /// port's replacement for `allocImage` → `clear2dView`.
    pub fn reset_graph(&mut self) {
        self.show_negative = false;
        self.xy_clear();
        for p in self.plots.iter_mut() {
            if p.scope_point_count > 0 {
                p.min_values = vec![f64::NAN; p.scope_point_count];
                p.max_values = vec![f64::NAN; p.scope_point_count];
                p.ptr = 0;
            }
        }
    }

    /// Port of `Scope.resetGraph(true)`, which is what the Reset button and
    /// `ScopeElm.reset` called. The difference from [`Scope::reset_graph`] is
    /// the `full` branch of the original's `ScopePlot.reset`: it re-bases each
    /// plot's sampling clock onto the current sim time
    /// (`lastUpdateTime = theSim.t`). Without it, rewinding `t` to 0 leaves
    /// `t - last_update_time` negative until the simulation catches up to the
    /// old time, so the ring pointer never advances and the scope appears
    /// frozen after a reset.
    pub fn reset_graph_full(&mut self, t: f64) {
        self.reset_graph();
        for p in self.plots.iter_mut() {
            p.last_update_time = t;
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
        // The original's `resetGraph` (and therefore every width change and
        // timebase change) ran `allocImage` → `clear2dView`, so the X-Y trace
        // starts over whenever the panel is re-laid-out.
        self.xy_clear();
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
        // NaN columns (never written) fail both comparisons above and drop
        // out; an all-empty window is left holding the scan sentinels, and
        // sentinels are not a signal the auto range or the overlay should see.
        if w == 0 || !max.is_finite() || !min.is_finite() {
            return None;
        }
        Some((max, min))
    }

    /// Statistics over the scope's **visible window**, ported from the
    /// original's `calcMaxAndMin`, `drawAverage`, `drawRMS`, `drawDutyCycle`
    /// and `drawFrequency`.
    ///
    /// The window is the `rect.width` columns ending one before the write
    /// pointer (see [`Scope::window_columns`]), not the whole ring: columns
    /// outside the window are samples the user cannot see, and averaging the
    /// whole ring let stale samples dictate the statistics and the auto range.
    /// Never-written slots carry the NaN sentinel rather than the original's
    /// indistinguishable `0.0`, and drop out of every walk below on the
    /// NaN-agnostic comparisons or an explicit `is_finite` guard.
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
        if self.plots.is_empty() {
            return;
        }
        if self.manual_scale() {
            return;
        }
        // `drawPlot` moved zero to the middle of the panel the first time it saw
        // a negative signal; that is part of the same per-frame pass.
        self.update_show_negative();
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

    // -----------------------------------------------------------------
    // Visible plots
    // -----------------------------------------------------------------

    /// Port of `Scope.calcVisiblePlots`: the raw plot indices the flags admit,
    /// in the original's order.
    ///
    /// In X-Y mode the visible plots are the first two plots; otherwise a plot
    /// is visible when its unit class is shown — voltage plots when `showV` is
    /// set, current plots when `showI` is, and every other unit class always.
    ///
    /// **The visible index is the index every per-plot control uses.** The
    /// original's `visiblePlots` was a second list, and `setManualScaleValue`,
    /// `setPlotPosition`, `setAcCoupled`, `removePlot` and `checkForSelection`
    /// all addressed it rather than `plots`; the setters here do the same, while
    /// [`Scope::stats`], [`Scope::spectrum`], the [`plot_window`] free function
    /// and the wasm `scopePlotData`/`scopePlotStats` keep taking raw indices.
    /// Use [`Scope::raw_plot`] to convert.
    ///
    /// The original also re-assigned each visible plot's colour (through
    /// `assignColor`) as it walked. Colours are not a pure function of the
    /// flags — the cycle depends on how many plots of each unit class came
    /// before — so that side effect stays where this port already does it,
    /// in [`Scope::resize`], and this method stays `&self`.
    pub fn visible_plots(&self) -> Vec<usize> {
        let mut visible = Vec::new();
        if self.plot_2d {
            // "In 2D mode the visible plots are the first two plots".
            for i in 0..self.plots.len().min(2) {
                visible.push(i);
            }
            return visible;
        }
        for (i, p) in self.plots.iter().enumerate() {
            if p.units == UNITS_V {
                if self.show_v() {
                    visible.push(i);
                }
            } else if p.units == UNITS_A {
                if self.show_i() {
                    visible.push(i);
                }
            } else {
                visible.push(i);
            }
        }
        visible
    }

    /// The raw plot index a visible index refers to, or `None` when out of
    /// range. The conversion [`Scope::visible_plots`] documents.
    pub fn raw_plot(&self, plot: usize) -> Option<usize> {
        self.visible_plots().get(plot).copied()
    }

    /// Reassign trace colours across visible plots, matching
    /// `Scope.calcVisiblePlots` (each unit class counts independently).
    pub fn reassign_colors(&mut self, printable: bool) {
        let visible = self.visible_plots();
        let (mut vc, mut ac, mut oc) = (0usize, 0usize, 0usize);
        for idx in visible {
            let Some(p) = self.plots.get_mut(idx) else {
                continue;
            };
            let count = match p.units {
                UNITS_V => {
                    let c = vc;
                    vc += 1;
                    c
                }
                UNITS_A => {
                    let c = ac;
                    ac += 1;
                    c
                }
                _ => {
                    let c = oc;
                    oc += 1;
                    c
                }
            };
            p.assign_color(count, printable);
        }
    }

    /// Port of `Scope.combine(Scope s)`: replace this scope's plots with its
    /// visible plots followed by `other`'s visible plots, clear `other`, and
    /// align ring size, timebase and colours.
    pub fn combine(&mut self, other: &mut Scope, t: f64, printable: bool) {
        let mut kept: Vec<ScopePlot> = self
            .visible_plots()
            .into_iter()
            .map(|i| self.plots[i].clone())
            .collect();
        let other_kept: Vec<ScopePlot> = other
            .visible_plots()
            .into_iter()
            .map(|i| other.plots[i].clone())
            .collect();
        for p in &other_kept {
            if p.units == UNITS_V {
                self.set_flag_bit(FLAG_SHOW_V, true);
            } else if p.units == UNITS_A {
                self.set_flag_bit(FLAG_SHOW_I, true);
            }
        }
        kept.extend(other_kept);
        other.plots.clear();
        other.elm = None;

        let spc = self.scope_point_count.max(1).next_power_of_two();
        let speed = self.speed.max(1);
        for p in &mut kept {
            if p.scope_point_count != spc || p.scope_plot_speed != speed {
                p.reset(spc, speed, t, false);
            }
        }
        self.plots = kept;
        self.elm = self.plots.first().and_then(|p| p.elm);
        self.xy_clear();
        self.reassign_colors(printable);
    }

    /// Port of `Scope.separate`: split this scope's visible plots into
    /// individual scopes, pairing adjacent `(VAL_VOLTAGE, VAL_CURRENT)` plots
    /// for the same element back into one scope just as the original did.
    pub fn separate(&self, elms: &[Box<dyn Elm>], t: f64, printable: bool) -> Vec<Scope> {
        let visible = self.visible_plots();
        let mut out = Vec::new();
        let mut last: Option<(Option<ElmRef>, i32)> = None;
        let spc = self.scope_point_count.max(1).next_power_of_two();
        let speed = self.speed.max(1);

        for (vi, &idx) in visible.iter().enumerate() {
            let Some(sp) = self.plots.get(idx) else {
                continue;
            };
            if let Some((last_elm, last_val)) = last {
                if last_elm == sp.elm && last_val == VAL_VOLTAGE && sp.value == VAL_CURRENT {
                    continue;
                }
            }

            let mut s = Scope::new();
            s.elm = sp.elm;
            s.speed = speed;
            s.scope_point_count = spc;
            s.scale = self.scale;
            s.scale_x = self.scale_x;
            s.scale_y = self.scale_y;
            s.flags = self.flags;
            s.plot_2d = self.plot_2d;

            if sp.value == VAL_VOLTAGE {
                let mut vp = ScopePlot::with_value(sp.elm, UNITS_V, VAL_VOLTAGE, sp.man_scale);
                vp.man_scale_set = sp.man_scale_set;
                vp.man_v_position = sp.man_v_position;
                vp.set_ac_coupled(sp.ac_coupled);
                vp.reset(spc, speed, t, true);
                s.plots.push(vp);
                s.set_flag_bit(FLAG_SHOW_V, true);

                // Match `Scope.addValue(0, ce)`: attach a current plot unless
                // the element is voltage-only (output/probe).
                let has_current = sp
                    .elm
                    .and_then(|e| elms.get(e))
                    .map(|ce| !is_voltage_only_scope_elm(ce.kind()))
                    .unwrap_or(false);
                if has_current {
                    // Preserve manual settings if the paired current plot sat
                    // right next to this voltage plot.
                    let paired = visible
                        .get(vi + 1)
                        .and_then(|&next_idx| self.plots.get(next_idx))
                        .filter(|np| np.elm == sp.elm && np.value == VAL_CURRENT);
                    let mut ip = ScopePlot::with_value(
                        sp.elm,
                        UNITS_A,
                        VAL_CURRENT,
                        paired.map(|p| p.man_scale).unwrap_or(1.0),
                    );
                    if let Some(p) = paired {
                        ip.man_scale_set = p.man_scale_set;
                        ip.man_v_position = p.man_v_position;
                    }
                    ip.reset(spc, speed, t, true);
                    s.plots.push(ip);
                }
            } else {
                let units = sp
                    .elm
                    .and_then(|e| elms.get(e))
                    .map(|ce| ce.get_scope_units(sp.value))
                    .unwrap_or(sp.units);
                let mut p = ScopePlot::with_value(sp.elm, units, sp.value, sp.man_scale);
                p.man_scale_set = sp.man_scale_set;
                p.man_v_position = sp.man_v_position;
                p.set_ac_coupled(sp.ac_coupled);
                p.reset(spc, speed, t, true);
                s.plots.push(p);
                if units == UNITS_V {
                    s.set_flag_bit(FLAG_SHOW_V, true);
                } else if units == UNITS_A {
                    s.set_flag_bit(FLAG_SHOW_I, true);
                }
            }

            s.reassign_colors(printable);
            last = Some((sp.elm, sp.value));
            out.push(s);
        }
        out
    }

    // -----------------------------------------------------------------
    // Time, grid and picking (the crosshair's inputs)
    // -----------------------------------------------------------------

    /// Seconds per ring slot: `max_time_step * speed`.
    ///
    /// This is the original's `sim.maxTimeStep * speed`, the interval one
    /// pixel column of the trace covers.
    pub fn sample_interval(&self, max_time_step: f64) -> f64 {
        max_time_step * self.speed as f64
    }

    /// The horizontal grid step `calcGridStepX` chose: the first value on the
    /// 1-2-5 ladder at or above 20 columns' worth of time.
    pub fn grid_step_x(&self, max_time_step: f64) -> f64 {
        let mut multptr = 0usize;
        let mut gsx = 1e-15;
        let ts = self.sample_interval(max_time_step);
        while gsx < ts * 20.0 && multptr < 200 {
            gsx *= GRID_MULTA[multptr % 3];
            multptr += 1;
        }
        gsx
    }

    /// The ring slot under `x_px`, where `x_px` is **relative to the left edge
    /// of the scope's rect** — the original computed
    /// `ip = (mouseX-rect.x+ipa) & (spc-1)`.
    ///
    /// `ipa` comes from the *first* plot (`plots.get(0).startIndex(rect.width)`,
    /// i.e. `ptr + scopePointCount - rect.width`), exactly as the original's
    /// `checkForSelection` and `drawCrosshairs` did, so every visible plot is
    /// read at the same column.
    ///
    /// `None` when there is no plot to take `ptr` from, the ring is empty, or
    /// `x_px` lies outside `0 .. width`. The original let the mask wrap such a
    /// coordinate; a hit-test wants the honest answer instead.
    pub fn column_at(&self, x_px: f64) -> Option<usize> {
        let p = self.plots.first()?;
        if p.scope_point_count == 0 || p.min_values.len() != p.scope_point_count {
            return None;
        }
        let (first, width) = self.window_columns(p);
        if width == 0 || !(0.0..width as f64).contains(&x_px) {
            return None;
        }
        Some((x_px as usize + first) & (p.scope_point_count - 1))
    }

    /// The simulation time under a crosshair, from `drawCrosshairs`:
    /// `t = sim.t - maxTimeStep*speed*(rect.x+rect.width-mouseX)`.
    ///
    /// Unlike [`Scope::column_at`] and [`Scope::pick_plot`], `x_px` here is in
    /// the same coordinate space as `rect` — the original passed the raw
    /// `sim.mouseCursorX` and subtracted `rect.x` as part of the formula. With
    /// the crosshair at the right edge this is `now`; at the left edge it is one
    /// full window (a timebase per column) earlier.
    pub fn time_at(&self, x_px: f64, now: f64, max_time_step: f64) -> f64 {
        now - self.sample_interval(max_time_step)
            * (self.rect.x as f64 + self.rect.width as f64 - x_px)
    }

    /// The vertical geometry of the first visible plot, or a zeroed
    /// [`GridGeometry`] when nothing is visible.
    ///
    /// See [`Scope::grid_geometry_for`] for the per-plot version, which is what
    /// a UI tracing a chosen plot needs.
    pub fn grid_geometry(&self) -> GridGeometry {
        self.grid_geometry_for(0).unwrap_or_default()
    }

    /// The vertical geometry of one **visible** plot: the `gridMid`, `gridMax`,
    /// `gridMult` and `plotOffset` arithmetic of `drawPlot`.
    ///
    /// `None` when there is no such visible plot.
    pub fn grid_geometry_for(&self, plot: usize) -> Option<GridGeometry> {
        let raw = *self.visible_plots().get(plot)?;
        self.grid_geometry_for_raw(raw)
    }

    /// [`Scope::grid_geometry_for`] for a raw plot index.
    fn grid_geometry_for_raw(&self, raw: usize) -> Option<GridGeometry> {
        let p = self.plots.get(raw)?;
        // Java's integer `maxy`; the panel is `2*maxy + 1` pixels tall and the
        // trace's y is `maxy - gridMult*(value + plotOffset)`.
        let maxy = ((self.rect.height - 1) / 2) as f64;
        if self.manual_scale() {
            // `getGridMaxFromManScale`: half the panel covers
            // `manDivisions/2 + 0.05` divisions of `manScale` each.
            let grid_max = (MAN_DIVISIONS as f64 / 2.0 + 0.05) * p.man_scale;
            let position_offset =
                grid_max * 2.0 * p.man_v_position as f64 / V_POSITION_STEPS as f64;
            let mult = if grid_max != 0.0 {
                maxy / grid_max
            } else {
                0.0
            };
            return Some(GridGeometry {
                mid: 0.0,
                max: grid_max,
                mult,
                offset: position_offset,
            });
        }
        let mut grid_max = *self.scale.get(p.units.max(0) as usize).unwrap_or(&0.0);
        let mut grid_mid = 0.0;
        let position_offset = 0.0;
        if let Some((all_same, max_value, min_value)) = self.visible_grid_bounds() {
            if all_same {
                // With every plot in the same unit class zero can move: to the
                // bottom of the panel when the signal never goes negative, to
                // the middle once it has.
                let mut mx = grid_max;
                let mut mn = 0.0;
                if self.max_scale() {
                    mx = max_value;
                    mn = min_value;
                } else if self.show_negative || min_value < (mx + mn) * 0.5 - (mx - mn) * 0.55 {
                    mn = -grid_max;
                }
                grid_mid = (mx + mn) * 0.5;
                grid_max = (mx - mn) * 0.55; // leave space at top and bottom
            }
        }
        let mult = if grid_max != 0.0 {
            maxy / grid_max
        } else {
            0.0
        };
        Some(GridGeometry {
            mid: grid_mid,
            max: grid_max,
            mult,
            offset: -grid_mid + position_offset,
        })
    }

    /// The scope-wide inputs every plot's grid geometry shares:
    /// `allPlotsSameUnits`, `maxValue` and `minValue` from `Scope.draw`'s
    /// `calcMaxAndMin(visiblePlots.firstElement().units)`.
    ///
    /// `None` when nothing is visible or the window holds no samples. The
    /// original left its `-1e8`/`1e8` sentinels in that case, which drew a
    /// nonsense grid; nothing to draw is the honest answer.
    ///
    /// The original recomputed these only when `allPlotsSameUnits || showMax ||
    /// showMin` and otherwise reused the previous frame's values; a core with no
    /// frame history computes them on demand.
    fn visible_grid_bounds(&self) -> Option<(bool, f64, f64)> {
        let visible = self.visible_plots();
        let &first = visible.first()?;
        let units = self.plots.get(first)?.units;
        let all_same = visible
            .iter()
            .all(|&r| self.plots.get(r).map(|p| p.units) == Some(units));
        let mut max = f64::NEG_INFINITY;
        let mut min = f64::INFINITY;
        for &r in &visible {
            if self.plots.get(r).map(|p| p.units) != Some(units) {
                continue;
            }
            if let Some((mx, mn)) = self.window_bounds(r) {
                max = max.max(mx);
                min = min.min(mn);
            }
        }
        if !max.is_finite() || !min.is_finite() {
            return None;
        }
        Some((all_same, max, min))
    }

    /// The `showNegative` update `drawPlot`'s auto-range branch performed: once
    /// the window has seen a value below `-0.05 * scale`, zero belongs at the
    /// middle of the panel and the flag stays set until
    /// [`Scope::reset_graph`].
    fn update_show_negative(&mut self) {
        if self.max_scale() || self.manual_scale() {
            return;
        }
        let Some((all_same, _, min_value)) = self.visible_grid_bounds() else {
            return;
        };
        if !all_same {
            return;
        }
        let Some(&first) = self.visible_plots().first() else {
            return;
        };
        let Some(p) = self.plots.get(first) else {
            return;
        };
        let grid_max = self
            .scale
            .get(p.units.max(0) as usize)
            .copied()
            .unwrap_or(0.0);
        if self.show_negative || min_value < grid_max * 0.5 - grid_max * 0.55 {
            self.show_negative = true;
        }
    }

    /// The visible plot whose trace passes nearest `y_px` in the column under
    /// `x_px`, ported from `Scope.checkForSelection`.
    ///
    /// Both coordinates are **relative to the scope's rect origin** (the
    /// original subtracted `rect.x`/`rect.y` from the mouse position), and the
    /// returned index is a **visible** index. `None` when the point is outside
    /// the rect, when no plot is visible, or when every trace is more than
    /// `10000` pixels away — the original's `bestdist` starting value, which is
    /// how a click far from any trace failed to select one.
    pub fn pick_plot(&self, x_px: f64, y_px: f64) -> Option<usize> {
        let visible = self.visible_plots();
        if visible.is_empty() {
            return None;
        }
        // `Rectangle.contains`: half-open on the right and bottom edges.
        if x_px < 0.0
            || y_px < 0.0
            || x_px >= self.rect.width as f64
            || y_px >= self.rect.height as f64
        {
            return None;
        }
        let ip = self.column_at(x_px)?;
        let maxy = ((self.rect.height - 1) / 2) as f64;
        let mut bestdist = 10000.0;
        let mut best = None;
        for (vi, &raw) in visible.iter().enumerate() {
            let Some(g) = self.grid_geometry_for_raw(raw) else {
                continue;
            };
            let Some(p) = self.plots.get(raw) else {
                continue;
            };
            let Some(v) = p.max_values.get(ip) else {
                continue;
            };
            // The original truncated these to `int`, so the trace's y is on the
            // pixel grid rather than between pixels.
            let maxvy = (g.mult * (v + g.offset)).trunc();
            let dist = (y_px - (maxy - maxvy)).abs();
            if dist < bestdist {
                bestdist = dist;
                best = Some(vi);
            }
        }
        best
    }

    // -----------------------------------------------------------------
    // Spectrum
    // -----------------------------------------------------------------

    /// The FFT of one plot's ring, or `None` when it cannot be computed.
    ///
    /// `plot` is a **raw** plot index: the original always transformed
    /// `visiblePlots.firstElement()` (falling back to the first plot at all),
    /// and which plot to show is the caller's decision.
    ///
    /// The transform input is the whole ring, newest first —
    /// `real[i] = 0.5 * (min + max)` of slot `(ptr - i) & (spc - 1)` — as
    /// `drawFFT` built it. The min/max average is deliberate and is what kills
    /// the 0 Hz spike: a column's `max` alone is biased above the signal and
    /// its `min` alone below, so either one leaves a DC term that buries the
    /// rest of the spectrum.
    ///
    /// The bins are `0 .. spc/2`; bin `i` is `i * bin_hz` Hz. Log-vs-linear
    /// scaling, colours and axis labelling are the GUI's business, so nothing
    /// but numbers comes back. `None` when the plot has no usable ring, or when
    /// the timestep or timebase is not positive (the original would have drawn
    /// an infinite frequency axis).
    pub fn spectrum(&mut self, plot: usize, max_time_step: f64) -> Option<Spectrum> {
        if !max_time_step.is_finite() || max_time_step <= 0.0 || self.speed <= 0 {
            return None;
        }
        let interval = self.sample_interval(max_time_step);
        let Scope {
            plots,
            fft,
            fft_real,
            fft_imag,
            ..
        } = self;
        let p = plots.get(plot)?;
        let spc = p.scope_point_count;
        if spc < 2 || !spc.is_power_of_two() {
            return None;
        }
        if p.min_values.len() != spc || p.max_values.len() != spc {
            return None;
        }
        // The original rebuilt its transform whenever the ring size changed and
        // kept it otherwise; this is the same cache, and the scratch buffers
        // are resized rather than reallocated on every frame.
        if fft.as_ref().map(|f| f.size()) != Some(spc) {
            *fft = Some(Fft::new(spc));
        }
        let f = fft.as_ref()?;
        fft_real.resize(spc, 0.0);
        fft_imag.resize(spc, 0.0);
        let mask = spc - 1;
        for (i, r) in fft_real.iter_mut().enumerate() {
            let slot = (p.ptr + spc - i) & mask;
            // Average max and min: the max alone would leave a positive DC term.
            // Empty columns enter as 0.0 — the padding the original's zeroed
            // buffers gave the transform; a NaN operand would poison every bin.
            let (lo, hi) = (p.min_values[slot], p.max_values[slot]);
            *r = if lo.is_finite() && hi.is_finite() {
                0.5 * (hi + lo)
            } else {
                0.0
            };
        }
        for v in fft_imag.iter_mut() {
            *v = 0.0;
        }
        f.fft(fft_real, fft_imag);
        let half = spc / 2;
        let magnitudes = (0..half)
            .map(|i| f.magnitude(fft_real[i], fft_imag[i]))
            .collect();
        Some(Spectrum {
            magnitudes,
            bin_hz: 1.0 / (interval * spc as f64),
            nyquist_hz: 1.0 / (2.0 * interval),
        })
    }

    // -----------------------------------------------------------------
    // X-Y plots
    // -----------------------------------------------------------------

    /// Port of the 2D half of `Scope.timeStep`: sample the first two visible
    /// plots into the X-Y ring.
    ///
    /// The original drew the pair into a persistent offscreen bitmap as it went
    /// (`drawTo`), fading it a little each frame. A core with no canvas cannot
    /// keep a bitmap, so this keeps a bounded ring of the samples instead and
    /// documents the divergence: a UI draws the whole ring and gets a trace
    /// whose length is bounded by [`XY_CAPACITY`] rather than by the fade, and
    /// one that survives a re-layout or an immediate redraw instead of living in
    /// a bitmap. Everything else — when the ring is cleared, how the scale
    /// grows, which plots are sampled — follows the original.
    pub fn xy_push(&mut self, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            // A non-finite pair would poison the ring for every later read.
            return;
        }
        if !self.manual_scale() {
            // `timeStep` grew the range in powers of two until the sample fit,
            // and wiped the trace when it had to (`if (newscale) clear2dView`).
            // A non-positive range would make the doubling loop below never
            // terminate, which the original never had to worry about because its
            // ranges start at 5 and 0.1 and are only ever doubled.
            if self.scale_x <= 0.0 || self.scale_x.is_nan() {
                self.scale_x = 1.0;
            }
            if self.scale_y <= 0.0 || self.scale_y.is_nan() {
                self.scale_y = 1.0;
            }
            let mut new_scale = false;
            let mut guard = 0;
            while (x > self.scale_x || x < -self.scale_x) && guard < 2000 {
                self.scale_x *= 2.0;
                new_scale = true;
                guard += 1;
            }
            guard = 0;
            while (y > self.scale_y || y < -self.scale_y) && guard < 2000 {
                self.scale_y *= 2.0;
                new_scale = true;
                guard += 1;
            }
            if new_scale {
                self.xy_clear();
            }
        }
        if self.xy.len() != XY_CAPACITY * 2 {
            self.xy = vec![0.0; XY_CAPACITY * 2];
            self.xy_head = 0;
            self.xy_full = false;
        }
        let head = self.xy_head % XY_CAPACITY;
        self.xy[2 * head] = x;
        self.xy[2 * head + 1] = y;
        self.xy_head = (head + 1) % XY_CAPACITY;
        if self.xy_head == 0 {
            self.xy_full = true;
        }
    }

    /// The X-Y samples, oldest first and interleaved as `[x0, y0, x1, y1, ...]`.
    pub fn xy_points(&self, out: &mut Vec<f64>) {
        out.clear();
        if self.xy.len() != XY_CAPACITY * 2 {
            return;
        }
        let count = self.xy_pair_count();
        let start = if self.xy_full { self.xy_head } else { 0 };
        for k in 0..count {
            let i = ((start + k) % XY_CAPACITY) * 2;
            out.push(self.xy[i]);
            out.push(self.xy[i + 1]);
        }
    }

    /// How many X-Y pairs the ring holds.
    pub fn xy_pair_count(&self) -> usize {
        if self.xy.len() != XY_CAPACITY * 2 {
            return 0;
        }
        if self.xy_full {
            XY_CAPACITY
        } else {
            self.xy_head
        }
    }

    /// Port of `Scope.clear2dView`: drop the X-Y trace. The original also
    /// cleared its offscreen image, which is the same act.
    pub fn xy_clear(&mut self) {
        self.xy_head = 0;
        self.xy_full = false;
    }

    /// The X-Y display range per axis, `(scale_x, scale_y)`.
    ///
    /// Under manual scale this is the first two plots' per-division scale, which
    /// is what the original's `timeStep` divided by; otherwise it is the range
    /// [`Scope::xy_push`] has grown to cover the samples.
    pub fn xy_scales(&self) -> (f64, f64) {
        if self.manual_scale() {
            let x = self
                .plots
                .first()
                .map(|p| p.man_scale)
                .unwrap_or(self.scale_x);
            let y = self
                .plots
                .get(1)
                .map(|p| p.man_scale)
                .unwrap_or(self.scale_y);
            (x, y)
        } else {
            (self.scale_x, self.scale_y)
        }
    }

    // -----------------------------------------------------------------
    // Setters a settings panel needs
    // -----------------------------------------------------------------

    /// Port of `Scope.setManualScale`. `plot` indices are not involved, but the
    /// plots it seeds are addressed the same way every other per-plot control
    /// is: by the raw list, since the original walked `plots` here too.
    ///
    /// `roundup` mirrors the original's two callers: the settings panel asked
    /// for a round number (`true`), a legacy file import did not (`false`).
    pub fn set_manual_scale(&mut self, value: bool, roundup: bool) {
        if value != self.manual_scale() {
            self.xy_clear();
        }
        self.set_flag_bit(FLAG_MAN_SCALE, value);
        for i in 0..self.plots.len() {
            if self.plots[i].man_scale_set {
                continue;
            }
            // The seed reads the scope's `scale[]`, so it is computed before the
            // plot is borrowed mutably.
            let units = self.plots[i].units;
            let man_scale = self.man_scale_from_max_scale(units, roundup);
            let p = &mut self.plots[i];
            p.man_scale = man_scale;
            p.man_v_position = 0;
            p.man_scale_set = true;
        }
    }

    /// Port of `Scope.setManualScaleValue`: set one **visible** plot's
    /// per-division scale and mark it as the user's choice.
    pub fn set_manual_scale_value(&mut self, plot: usize, per_div: f64) {
        let Some(raw) = self.raw_plot(plot) else {
            return; // the original returned, "shouldn't happen, but just in case"
        };
        self.xy_clear();
        if let Some(p) = self.plots.get_mut(raw) {
            p.man_scale = per_div;
            p.man_scale_set = true;
        }
    }

    /// Port of `Scope.setPlotPosition`: move one **visible** plot up or down the
    /// panel, in `V_POSITION_STEPS` units where `0` is the centre and the
    /// scrollbar's travel is `±V_POSITION_STEPS`.
    pub fn set_plot_position(&mut self, plot: usize, v: f64) {
        let Some(raw) = self.raw_plot(plot) else {
            return;
        };
        if let Some(p) = self.plots.get_mut(raw) {
            p.man_v_position = (v.trunc() as i32).clamp(-V_POSITION_STEPS, V_POSITION_STEPS);
        }
    }

    /// Port of `ScopePlot.setAcCoupled` for one **visible** plot: only a
    /// voltage plot can be AC coupled, and asking for it on any other unit
    /// class clears the flag instead.
    pub fn set_plot_ac_coupled(&mut self, plot: usize, on: bool) {
        let Some(raw) = self.raw_plot(plot) else {
            return;
        };
        if let Some(p) = self.plots.get_mut(raw) {
            p.set_ac_coupled(on);
        }
    }

    /// Port of `Scope.setText`.
    pub fn set_text(&mut self, text: &str) {
        self.text = Some(text.to_string());
    }

    /// Port of `Scope.setManualScale`'s companion, `getManScaleFromMaxScale`:
    /// the per-division value the auto range implies.
    pub fn man_scale_from_max_scale(&self, units: i32, roundup: bool) -> f64 {
        let mut s = self
            .scale
            .get(units.max(0) as usize)
            .copied()
            .unwrap_or(1.0);
        if units > UNITS_A {
            // "I think all units other than V and A can only be positive"; the
            // panel shows half as much of them per division.
            s *= 0.5;
        }
        let per_div = 2.0 * s / MAN_DIVISIONS as f64;
        if roundup {
            next_highest_scale(per_div)
        } else {
            per_div
        }
    }

    /// The "plot V vs I" menu command: X-Y mode with the first two plots as the
    /// two axes.
    ///
    /// The original (`plotxy`) replaced `plots` with `visiblePlots` and called
    /// `resetGraph`, which also cleared the 2D image. This port keeps the plot
    /// list intact — losing the voltage and current plots would be a data loss
    /// no core caller can undo — and reads the first two *visible* plots for the
    /// trace, which in 2D mode ([`Scope::visible_plots`]) are the first two
    /// plots anyway.
    pub fn set_plot_xy(&mut self, on: bool) {
        self.plot_2d = on;
        self.set_flag_bit(FLAG_PLOT_XY, on);
        self.set_flag_bit(FLAG_PLOT2D, on);
        self.reset_graph();
    }

    /// Port of the `showvvsi` menu command: X-Y mode on and off, which always
    /// leaves the "plot x/y" flag cleared.
    pub fn set_plot_2d(&mut self, on: bool) {
        self.plot_2d = on;
        self.set_flag_bit(FLAG_PLOT2D, on);
        self.set_flag_bit(FLAG_PLOT_XY, false);
        self.reset_graph();
    }

    /// Set a flag the way the original's **menu commands** did, rather than the
    /// way [`Scope::set_flag_bit`] does: with the side effects each command
    /// carried.
    ///
    /// Where a menu entry toggled its flag, `on` is taken as the state the
    /// caller wants (a settings panel knows what it asked for), except for
    /// "max scale" in X-Y mode, where the original's `maxScale()` never touched
    /// the flag at all.
    ///
    /// * `FLAG_MAN_SCALE` — `setManualScale(on, true)`: entering manual mode
    ///   seeds a sensible per-division value for every plot that has none, and
    ///   the change clears the X-Y trace.
    /// * `FLAG_SHOW_FFT` — `showFFT`: turning the spectrum off drops the cached
    ///   transform.
    /// * `FLAG_PLOT2D` — `showvvsi`: resets the graph (and so the X-Y ring).
    /// * `FLAG_PLOT_XY` — `plotxy`: turns 2D mode on with it, and resets.
    /// * `FLAG_MAX_SCALE` — `maxScale`: clears `showNegative`; in 2D mode it
    ///   shrinks every range by `1e-8` instead of touching the flag, which is
    ///   the original's "zoom out until the trace fits" for an X-Y plot.
    /// * `FLAG_SHOW_V` / `FLAG_SHOW_I` — the originals also switched the scope
    ///   to a plot the element supports when the requested unit class had none
    ///   (`setValue`, which needs the element list and the reference element);
    ///   that side effect is not reproduced here.
    pub fn set_flag_with_effects(&mut self, bit: i32, on: bool) {
        match bit {
            FLAG_MAN_SCALE => self.set_manual_scale(on, true),
            FLAG_SHOW_FFT => {
                self.set_flag_bit(bit, on);
                if !on {
                    self.fft = None;
                }
            }
            FLAG_PLOT2D => self.set_plot_2d(on),
            FLAG_PLOT_XY => self.set_plot_xy(on),
            FLAG_MAX_SCALE => {
                if self.plot_2d {
                    for s in self.scale.iter_mut() {
                        *s *= 1e-8;
                    }
                    self.scale_x *= 1e-8;
                    self.scale_y *= 1e-8;
                    return;
                }
                self.set_flag_bit(bit, on);
                self.show_negative = false;
            }
            _ => self.set_flag_bit(bit, on),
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
                self.plots
                    .push(ScopePlot::with_value(Some(ne), u, val, 1.0));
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

/// One plot's frequency-domain data, from [`Scope::spectrum`].
#[derive(Clone, Debug, PartialEq)]
pub struct Spectrum {
    /// `scope_point_count / 2` magnitudes; index `i` is `i * bin_hz` Hz.
    pub magnitudes: Vec<f64>,
    /// Hz per bin, `1 / (max_time_step * speed * scope_point_count)`.
    pub bin_hz: f64,
    /// Hz of the last bin, `1 / (2 * max_time_step * speed)`.
    pub nyquist_hz: f64,
}

/// The vertical geometry of one plot, lifted out of the original's `drawPlot`
/// so a UI can hit-test and snap a crosshair without re-deriving it.
///
/// A value `v` is drawn at `maxy - mult * (v + offset)` where the panel is
/// `2*maxy + 1` pixels tall and `maxy = (rect.height - 1) / 2` — the original's
/// `maxy - (int)(plot.gridMult*(v+plot.plotOffset))`. `mid` is the value at the
/// vertical centre, and `max * 1.1` is the top of the panel when the auto range
/// is centring zero (`mid` and `offset` are `-mid` there); under manual scale
/// `max` is `(manDivisions/2 + 0.05) * manScale` and `offset` additionally
/// carries the plot's vertical position.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GridGeometry {
    pub mid: f64,
    pub max: f64,
    pub mult: f64,
    pub offset: f64,
}

/// Port of `ScopePropertiesDialog.nextHighestScale`: the first value on the
/// `1-2-5` ladder (the original's `multa` cycle) at or above `d`, starting from
/// `MIN_MAN_SCALE`.
///
/// `d` is nudged up by 0.1% first so that a value already on the ladder steps to
/// the next rung rather than landing on the rung itself — with one exception:
/// rounding can put the product a hair below the rung, in which case the rung
/// itself is returned.
pub fn next_highest_scale(d: f64) -> f64 {
    let d = d * 1.001;
    let mut s = MIN_MAN_SCALE;
    let mut a = 0usize;
    // A ladder step multiplies by at most 2.5, so 200 steps cover far more
    // decades than any scale can need; the bound keeps a pathological input
    // (an infinite range) from spinning.
    while s < d && a < 200 {
        s *= GRID_MULTA[a % 3];
        a += 1;
    }
    s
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
/// skip the leading empty columns and report the polarity of the first column
/// that holds a sample, together with the index the analysis starts at.
///
/// The original's empty columns were zeros (it zeroed the buffers and wrote
/// forward from there) and it skipped them; this port's are NaN sentinels and
/// a folded-in `0.0` column that was never sampled, so both are skipped here
/// — the statistics must not see the padding. When the window holds no
/// samples at all the index ends up at `w`, so the walk that follows does
/// nothing at all.
fn skip_leading_zeros(p: &ScopePlot, first: usize, w: usize, mid: f64) -> (i32, usize) {
    let mask = p.scope_point_count - 1;
    let mut state = -1;
    let mut i = 0;
    while i < w {
        let v = p.max_values[(first + i) & mask];
        if v.is_finite() && v != 0.0 {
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
    // The baseline is the mean of the whole window — padding included, as in
    // the original, which does not skip it here. NaN sentinel columns count as
    // the zero the original's buffers held, so only a real sample moves the
    // baseline.
    let mut avg = 0.0;
    for i in 0..w {
        let t = (first + i) & mask;
        if p.max_values[t].is_finite() {
            avg += p.min_values[t] + p.max_values[t];
        }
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
///
/// Columns no sample has ever reached read NaN (the sentinel), not `0.0`: a
/// GUI must break the trace at non-finite columns rather than draw padding as
/// a flat line. Both front ends do.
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

/// True for elements whose default scope has voltage only and no current plot
/// (`OutputElm`, `LogicOutputElm`, `AudioOutputElm`, `ProbeElm`), matching
/// `Scope.addValue(0, ce)`.
fn is_voltage_only_scope_elm(kind: crate::elm::ElmKind) -> bool {
    use crate::elm::{is_a, ElmKind as K};
    is_a(kind, K::Output)
        || is_a(kind, K::LogicOutput)
        || is_a(kind, K::AudioOutput)
        || is_a(kind, K::Probe)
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
        assert_eq!(
            export_as_dec_or_hex(FLAG_PERPLOTFLAGS, FLAG_PERPLOTFLAGS),
            "x40000"
        );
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
                let want = (2.0 * std::f64::consts::PI * FREQ * j * MAX_TS).sin();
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

    #[test]
    fn the_reset_button_rebases_the_sampling_clock() {
        // Regression test for the frozen scope bar. `reset_action` rewinds sim
        // time to 0 and full-clears the graphs; the plain clear keeps the old
        // `last_update_time`, so if that were all Reset did, the advance
        // condition `t - last_update_time >= interval` would stay false until
        // the simulation caught up to the pre-reset time and the ring pointer
        // would never move again.
        const MAX_TS: f64 = 5e-6;
        let mut rail: Box<dyn Elm> = Box::new(RailElm::new(0, 0, WF_AC));
        rail.alloc_nodes();
        rail.base_mut().volts[0] = 1.0;
        let elms = std::slice::from_ref(&rail);

        let mut s = windowed_scope(4);
        for i in 0..400 {
            s.time_step(elms, i as f64 * MAX_TS, MAX_TS);
        }
        assert!(s.plots[0].ptr > 50, "the ring advanced while running");

        // What the original's plain `resetGraph` callers leave behind, shown
        // here as the freeze itself: at a rewound `t` the stale clock holds
        // the pointer at 0.
        s.reset_graph();
        for i in 0..40 {
            s.time_step(elms, i as f64 * MAX_TS, MAX_TS);
        }
        assert_eq!(
            s.plots[0].ptr, 0,
            "a plain clear leaves the clock in the future"
        );

        // The Reset button's full clear re-bases the clock onto the new time:
        // rolling again. The interval is `maxTimeStep * speed` = 20 µs, so the
        // 40 replayed timesteps advance the pointer about ten times.
        s.reset_graph_full(0.0);
        for i in 0..40 {
            s.time_step(elms, i as f64 * MAX_TS, MAX_TS);
        }
        assert!(
            s.plots[0].ptr >= 8,
            "the ring must advance again after a reset, got ptr {}",
            s.plots[0].ptr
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
        assert!(
            p.min_values.iter().all(|v| v.is_nan()) && p.max_values.iter().all(|v| v.is_nan()),
            "the discarded ring reads as empty, not as invented zeros"
        );
    }

    #[test]
    fn the_first_sample_initialises_its_empty_column() {
        // Every comparison against NaN is false, so a sentinel column cannot
        // be reached through the envelope path — the first value to land in a
        // column must write both edges, or a fresh scope loses the interval
        // before its first pointer advance.
        const MAX_TS: f64 = 5e-6;
        let mut rail: Box<dyn Elm> = Box::new(RailElm::new(0, 0, WF_AC));
        rail.alloc_nodes();
        rail.base_mut().volts[0] = 3.0;

        let mut s = scope_with_plot();
        s.set_rect(0, 0, 64, 40, 0.0);
        s.set_speed(4, 0.0);
        // Half an interval: the pointer does not advance, but column 0 is no
        // longer empty.
        s.time_step(std::slice::from_ref(&rail), MAX_TS * 2.0, MAX_TS);
        assert_eq!(s.plots[0].ptr, 0);
        assert_eq!(
            (s.plots[0].min_values[0], s.plots[0].max_values[0]),
            (3.0, 3.0),
            "the first sample initialises the column"
        );
        // A smaller value inside the same interval envelopes it downward.
        rail.base_mut().volts[0] = 1.0;
        s.time_step(std::slice::from_ref(&rail), MAX_TS * 2.5, MAX_TS);
        assert_eq!(
            (s.plots[0].min_values[0], s.plots[0].max_values[0]),
            (1.0, 3.0),
            "later samples envelope the initialised column"
        );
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
        let stats = PlotStats {
            max: 3.0,
            min: -1.0,
            average: 0.0,
            rms: 0.0,
            duty_cycle: 0.0,
            frequency: 0.0,
        };
        let mut scale = 0.5;
        calc_plot_scale(&stats, &mut scale, false);
        assert_eq!(scale, 4.0);
        // The peak is the largest absolute value, not the peak-to-peak range:
        // a window from -5 to 0.1 needs 8, not 0.64*4.
        let stats = PlotStats {
            max: 0.1,
            min: -5.0,
            average: 0.0,
            rms: 0.0,
            duty_cycle: 0.0,
            frequency: 0.0,
        };
        let mut scale = 0.5;
        calc_plot_scale(&stats, &mut scale, false);
        assert_eq!(scale, 8.0);
        // "Max scale" pins the scale to the peak instead of doubling past it.
        let stats = PlotStats {
            max: 3.0,
            min: -1.0,
            average: 0.0,
            rms: 0.0,
            duty_cycle: 0.0,
            frequency: 0.0,
        };
        let mut scale = 0.5;
        calc_plot_scale(&stats, &mut scale, true);
        assert_eq!(scale, 3.0);
        // A flat window leaves the scale alone (and never divides by zero).
        let stats = PlotStats {
            max: 0.0,
            min: 0.0,
            average: 0.0,
            rms: 0.0,
            duty_cycle: 0.0,
            frequency: 0.0,
        };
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
        assert_eq!(
            s.scale[UNITS_V as usize], 0.5,
            "the fixture starts at the default"
        );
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
        assert_close(
            st.frequency,
            1.0 / (PERIOD as f64 * MAX_TS * 4.0),
            0.02,
            "sine frequency",
        );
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
        assert_close(
            st.frequency,
            1.0 / (PERIOD as f64 * MAX_TS * 4.0),
            1e-9,
            "frequency",
        );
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
        assert_close(
            st.rms,
            1.0 / 2.0f64.sqrt(),
            1e-3,
            "rms ignores the stale ring",
        );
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
        // Part of the window is unwritten slots (NaN sentinels, distinguishable
        // from a real 0 V sample) and the rest is a 2 V-offset sine:
        // 2 + sin, 150 columns of a 62-column period, so 2.4 periods. The
        // period avoids the sample grid on purpose: were the threshold to fall
        // exactly on a sample (as it does for a 60-column period), a rounding
        // difference would drop one column from the measured cycle.
        const MAX_TS: f64 = 5e-6;
        const PERIOD: usize = 62;
        let mut s = windowed_scope(4);
        s.plots[0].ptr = 150;
        // The window is columns 206..255 (never written) and 0..149 (the
        // signal), oldest first, so the empty columns are the leading ones
        // that the statistics skip.
        let values: Vec<f64> = (0..150)
            .map(|k| 2.0 + (2.0 * std::f64::consts::PI * k as f64 / PERIOD as f64).sin())
            .collect();
        fill_columns(&mut s.plots[0], 0, &values);
        assert_eq!(
            s.plots[0].max_values.iter().filter(|v| v.is_nan()).count(),
            106,
            "the rest of the ring is untouched (NaN, not an invented 0 V)"
        );

        let st = s.stats(0, MAX_TS).expect("statistics");
        // One whole cycle of 2 + sin averages 2 exactly (the sine cancels over
        // any whole period). Averaging the ring instead — the whole-ring walk —
        // mixes in the 106 unwritten slots and gives ≈1.24.
        assert_close(st.average, 2.0, 1e-6, "average over one cycle");
        // Its RMS is √(2² + 1²/2) = √4.5: the DC term plus the sine's variance.
        // Over the whole ring it would be √(150 × 4.5 / 256) ≈ 1.62.
        assert_close(st.rms, 4.5f64.sqrt(), 1e-6, "rms over one cycle");
        // The frequency baseline counts the empty columns as the zero padding
        // the original's buffers held, and the step from that baseline into
        // the first signal column counts as a rising crossing — so the period
        // lengths here are skewed and the estimate is a few percent low. The
        // dedicated tests pin the value; this pins that a partly-written
        // window still yields one at all.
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

    // ---- visible plots ---------------------------------------------------

    /// Volts, amps, volts and watts: one plot per branch of
    /// `calcVisiblePlots`, so the flags can be seen to pick different subsets.
    fn four_plot_scope() -> Scope {
        let mut s = Scope::new();
        s.plots
            .push(ScopePlot::with_value(Some(0), UNITS_V, VAL_VOLTAGE, 1.0));
        s.plots
            .push(ScopePlot::with_value(Some(0), UNITS_A, VAL_CURRENT, 1.0));
        s.plots
            .push(ScopePlot::with_value(Some(1), UNITS_V, VAL_VOLTAGE, 1.0));
        s.plots
            .push(ScopePlot::with_value(Some(1), UNITS_W, VAL_POWER, 1.0));
        s
    }

    #[test]
    fn visible_plots_follow_the_flags() {
        let mut s = four_plot_scope();
        // Nothing is shown to begin with, and a unit class the flags do not
        // mention (watts) is always visible.
        assert_eq!(s.visible_plots(), vec![3]);

        s.set_flags(FLAG_SHOW_V);
        assert_eq!(s.visible_plots(), vec![0, 2, 3]);

        s.set_flags(FLAG_SHOW_V | FLAG_SHOW_I);
        assert_eq!(s.visible_plots(), vec![0, 1, 2, 3]);

        // X-Y mode shows the first two plots whatever the flags say.
        s.set_flags(FLAG_PLOT2D);
        s.plot_2d = true;
        assert_eq!(s.visible_plots(), vec![0, 1]);

        // A single plot cannot make a pair.
        s.plots.truncate(1);
        assert_eq!(s.visible_plots(), vec![0]);
        s.plots.clear();
        assert!(s.visible_plots().is_empty());
    }

    #[test]
    fn raw_plot_is_the_inverse_of_the_visible_index() {
        let mut s = four_plot_scope();
        s.set_flags(FLAG_SHOW_I);
        assert_eq!(s.visible_plots(), vec![1, 3]);
        assert_eq!(s.raw_plot(0), Some(1));
        assert_eq!(s.raw_plot(1), Some(3));
        assert_eq!(s.raw_plot(2), None);
    }

    // ---- time, columns and picking ---------------------------------------

    /// A 64-column scope with a 40-pixel-tall panel, at `(10, 20)`.
    fn small_scope() -> Scope {
        let mut s = scope_with_plot();
        s.set_rect(10, 20, 64, 40, 0.0);
        assert_eq!(s.scope_point_count, 64);
        s
    }

    #[test]
    fn sample_interval_is_the_timebase_times_the_timestep() {
        let mut s = small_scope();
        s.set_speed(4, 0.0);
        assert_eq!(s.sample_interval(5e-6), 2e-5);
    }

    #[test]
    fn column_at_reads_the_newest_sample_column() {
        const MAX_TS: f64 = 5e-6;
        let mut rail: Box<dyn Elm> = Box::new(RailElm::new(0, 0, WF_AC));
        rail.alloc_nodes();

        let mut s = small_scope();
        s.set_speed(1, 0.0);
        // One column per timestep, so after ten timesteps the write pointer is
        // at 10 and the newest *complete* column is 9.
        for i in 1..=10 {
            s.time_step(std::slice::from_ref(&rail), i as f64 * MAX_TS, MAX_TS);
        }
        let ptr = s.plots[0].ptr;
        // Ten intervals of 5 µs each, to within the accumulation of
        // `lastUpdateTime`; the assertion below is derived from where the ring
        // actually points rather than from an exact count.
        assert!(ptr >= 9, "the ring advanced once per timestep, ptr = {ptr}");
        assert_eq!(
            s.column_at(63.0),
            Some((ptr + 63) & 63),
            "the right edge is the newest sample, one before the write pointer"
        );
        assert_eq!(
            s.column_at(0.0),
            Some(ptr & 63),
            "the left edge is one full window back from it"
        );
        // Outside the panel there is no column, and the original's mask would
        // have wrapped a coordinate from somewhere else entirely.
        assert_eq!(s.column_at(-1.0), None);
        assert_eq!(s.column_at(64.0), None);
        assert_eq!(s.column_at(f64::NAN), None);
    }

    #[test]
    fn time_at_reads_now_at_the_right_edge() {
        const MAX_TS: f64 = 5e-6;
        let mut s = small_scope();
        s.set_speed(4, 0.0);
        let interval = 2e-5;
        let now = 0.1234;
        // `drawCrosshairs` measured from the rect's own origin, so the right
        // edge of the panel is "now" and the left edge is one full window back.
        assert_close(
            s.time_at(s.rect.x as f64 + s.rect.width as f64, now, MAX_TS),
            now,
            1e-12,
            "right edge",
        );
        assert_close(
            s.time_at(s.rect.x as f64, now, MAX_TS),
            now - interval * 64.0,
            1e-12,
            "left edge",
        );
    }

    /// `windowed_scope` with its volts plot shown and a 41-pixel-tall panel, so
    /// the original's integer `maxy = (rect.height - 1) / 2` is exactly 20.
    fn grid_scope(speed: i32) -> Scope {
        let mut s = windowed_scope(speed);
        s.set_flags(FLAG_SHOW_V);
        s.set_rect(0, 0, 200, 41, 0.0);
        assert_eq!(s.visible_plots(), vec![0]);
        s
    }

    #[test]
    fn grid_geometry_puts_zero_at_the_bottom_for_a_positive_signal() {
        let mut s = grid_scope(1);
        s.plots[0].min_values.iter_mut().for_each(|v| *v = 0.0);
        s.plots[0].max_values.iter_mut().for_each(|v| *v = 0.5);
        s.scale[UNITS_V as usize] = 1.0;
        let g = s.grid_geometry();
        // Never negative, so `mn` stays 0: mid = (1+0)/2, max = (1-0)*0.55.
        assert_close(g.mid, 0.5, 1e-12, "mid");
        assert_close(g.max, 0.55, 1e-12, "max");
        assert_close(g.offset, -0.5, 1e-12, "offset");
        assert_close(g.mult, 20.0 / 0.55, 1e-12, "mult");
        // 0 V therefore lands near the bottom of the panel — y = maxy - mult*(0
        // + offset) = 20 + 18.18 = 38.18, with the bottom edge at 2*maxy = 40 —
        // and the middle of the panel (y = maxy = 20) is 0.5 V.
        let y0 = 20.0 - g.mult * (0.0 + g.offset);
        let y_mid = 20.0 - g.mult * (0.5 + g.offset);
        assert!(y0 > 0.9 * 40.0 && y0 < 40.0, "0 V is at {y0} px");
        assert_close(y_mid, 20.0, 1e-12, "0.5 V is the centre of the panel");
        assert!(!s.show_negative);
    }

    #[test]
    fn grid_geometry_centres_zero_for_a_bipolar_signal() {
        let mut s = grid_scope(1);
        s.plots[0].min_values.iter_mut().for_each(|v| *v = -0.5);
        s.plots[0].max_values.iter_mut().for_each(|v| *v = 1.0);
        s.scale[UNITS_V as usize] = 1.0;
        let g = s.grid_geometry();
        // min < -0.05*scale, so `mn` becomes -gridMax and zero moves to the
        // middle: mid = 0, max = (1-(-1))*0.55.
        assert_close(g.mid, 0.0, 1e-12, "mid");
        assert_close(g.max, 1.1, 1e-12, "max");
        assert_close(g.offset, 0.0, 1e-12, "offset");
        assert_close(g.mult, 20.0 / 1.1, 1e-12, "mult");
        assert!(!s.show_negative, "the flag itself is `drawPlot`'s job");
        // The per-frame pass is where the flag moves, and it makes the grid
        // geometry above the sticky one from then on.
        s.advance_auto_scale();
        assert!(s.show_negative);
    }

    #[test]
    fn grid_geometry_follows_the_manual_scale_and_position() {
        let mut s = grid_scope(1);
        s.set_flag_bit(FLAG_MAN_SCALE, true);
        s.plots[0].man_scale = 2.0;
        s.plots[0].man_v_position = 100; // half way to the top
        let g = s.grid_geometry();
        // `getGridMaxFromManScale` = (manDivisions/2 + 0.05) * manScale.
        assert_close(g.max, 4.05 * 2.0, 1e-12, "max");
        assert_close(g.mid, 0.0, 1e-12, "mid");
        // positionOffset = gridMax * 2 * manVPosition / V_POSITION_STEPS.
        assert_close(g.offset, 8.1, 1e-12, "offset");
        assert_close(g.mult, 20.0 / 8.1, 1e-12, "mult");
    }

    #[test]
    fn grid_geometry_has_no_answer_without_a_visible_plot() {
        let s = small_scope(); // one volts plot, `showV` clear
        assert!(s.visible_plots().is_empty());
        assert_eq!(s.grid_geometry(), GridGeometry::default());
        assert_eq!(s.grid_geometry_for(0), None);
        assert_eq!(s.pick_plot(0.0, 0.0), None);
    }

    /// A scope with two volts plots, both visible, whose traces sit at
    /// different heights: plot 0 flat at 0 V and plot 1 flat at 0.5 V.
    fn two_trace_scope() -> Scope {
        let mut s = Scope::new();
        s.plots
            .push(ScopePlot::with_value(Some(0), UNITS_V, VAL_VOLTAGE, 1.0));
        s.plots
            .push(ScopePlot::with_value(Some(1), UNITS_V, VAL_VOLTAGE, 1.0));
        s.set_flags(FLAG_SHOW_V);
        s.set_rect(0, 0, 64, 41, 0.0);
        assert_eq!(s.visible_plots(), vec![0, 1]);
        for (i, v) in [(0, 0.0), (1, 0.5)] {
            s.plots[i].min_values.iter_mut().for_each(|x| *x = v);
            s.plots[i].max_values.iter_mut().for_each(|x| *x = v);
        }
        // `scale[V]` is the constructor's 0.5, so the panel shows 0.5 V; the
        // window's peak of 0.5 fits it, zero stays at the bottom and the two
        // traces land at y = maxy - mult*(v - 0.25) with maxy = 20 and
        // mult = 20/0.275: 0 V → 38 px, 0.5 V → 2 px.
        s.scale[UNITS_V as usize] = 0.5;
        s
    }

    #[test]
    fn picking_picks_the_nearer_trace() {
        let s = two_trace_scope();
        let g = s.grid_geometry();
        assert_close(g.mult, 20.0 / 0.275, 1e-12, "mult");
        let y0 = 20.0 - g.mult * (0.0 + g.offset);
        let y1 = 20.0 - g.mult * (0.5 + g.offset);
        assert!(y0 > y1, "0 V is the lower trace: {y0} against {y1}");

        assert_eq!(s.pick_plot(10.0, y0), Some(0));
        assert_eq!(s.pick_plot(10.0, y1), Some(1));
        assert_eq!(s.pick_plot(10.0, y0 + 1.0), Some(0));
        assert_eq!(s.pick_plot(10.0, y1 - 1.0), Some(1));
        // Exactly between them the original's `dist < bestdist` kept the first.
        assert_eq!(s.pick_plot(10.0, (y0 + y1) / 2.0), Some(0));
    }

    #[test]
    fn picking_a_point_outside_the_rect_selects_nothing() {
        let s = two_trace_scope();
        assert_eq!(s.pick_plot(-1.0, 20.0), None, "left of the panel");
        assert_eq!(s.pick_plot(64.0, 20.0), None, "right of the panel");
        assert_eq!(s.pick_plot(10.0, -1.0), None, "above the panel");
        assert_eq!(s.pick_plot(10.0, 41.0), None, "below the panel");
        assert_eq!(s.pick_plot(10.0, 40.0), Some(0), "the last row is inside");
    }

    // ---- spectrum --------------------------------------------------------

    #[test]
    fn a_tone_lands_in_the_bin_for_its_frequency() {
        const MAX_TS: f64 = 5e-6;
        // 16 columns per period at 4 timesteps of 5 µs per column is 80 µs —
        // 12.5 kHz. A 256-column ring holds 16 whole periods, so the tone falls
        // exactly on bin 256/16 = 16 with no leakage.
        const PERIOD: usize = 16;
        let mut s = windowed_scope(4);
        for i in 0..s.plots[0].scope_point_count {
            let v = (2.0 * std::f64::consts::PI * i as f64 / PERIOD as f64).sin();
            s.plots[0].min_values[i] = v;
            s.plots[0].max_values[i] = v;
        }
        let spec = s.spectrum(0, MAX_TS).expect("spectrum");

        assert_eq!(spec.magnitudes.len(), 128, "bins 0..spc/2");
        // binHz = 1/(5 µs × 4 × 256) = 1/5.12 ms = 195.3125 Hz; the Nyquist
        // frequency is half the sampling rate 1/(20 µs) = 50 kHz.
        assert_close(spec.bin_hz, 195.3125, 1e-9, "bin width");
        assert_close(spec.nyquist_hz, 25000.0, 1e-9, "Nyquist");

        let peak = (0..spec.magnitudes.len())
            .max_by(|a, b| {
                spec.magnitudes[*a]
                    .partial_cmp(&spec.magnitudes[*b])
                    .unwrap()
            })
            .unwrap();
        assert_eq!(peak, PERIOD, "the 3125 Hz tone belongs in bin 16");
        assert_close(
            peak as f64 * spec.bin_hz,
            1.0 / (PERIOD as f64 * MAX_TS * 4.0),
            1e-9,
            "bin frequency against 1/period",
        );
        // A full-scale sine splits its amplitude between ±bin, so half of it
        // shows at +16 — and the min/max average leaves nothing at 0 Hz beyond
        // the transform's own rounding.
        assert_close(spec.magnitudes[peak], 0.5, 1e-9, "tone magnitude");
        assert!(
            spec.magnitudes[0] < 1e-15,
            "the tone has no DC term: bin 0 is {}",
            spec.magnitudes[0]
        );
    }

    #[test]
    fn the_min_max_average_is_what_kills_the_zero_hz_spike() {
        // `drawFFT` averages min and max of each column for a reason: taking
        // `maxValues[i]` alone leaves every column at or above the signal, so
        // the series has a positive mean that shows up as a 0 Hz spike big
        // enough to hide the rest of the spectrum. Here every column swings
        // between -1 and +1 (as a column of a sampled sine does), so the
        // averages cancel exactly.
        const MAX_TS: f64 = 5e-6;
        let mut s = windowed_scope(4);
        for i in 0..s.plots[0].scope_point_count {
            s.plots[0].min_values[i] = -1.0;
            s.plots[0].max_values[i] = 1.0;
        }
        let spec = s.spectrum(0, MAX_TS).expect("spectrum");
        assert_close(spec.magnitudes[0], 0.0, 1e-12, "averaged series has no DC");

        // What the max-only series would have carried: a flat +1 V, i.e. unity
        // in bin 0 (the FFT's magnitude is normalised by the point count).
        let fft = Fft::new(256);
        let mut real = vec![1.0; 256];
        let mut imag = vec![0.0; 256];
        fft.fft(&mut real, &mut imag);
        assert_close(fft.magnitude(real[0], imag[0]), 1.0, 1e-9, "max-only DC");
    }

    #[test]
    fn a_constant_reports_its_own_value_in_bin_zero() {
        const MAX_TS: f64 = 5e-6;
        let mut s = windowed_scope(4);
        for i in 0..s.plots[0].scope_point_count {
            s.plots[0].min_values[i] = 5.0;
            s.plots[0].max_values[i] = 5.0;
        }
        let spec = s.spectrum(0, MAX_TS).expect("spectrum");
        assert_close(spec.magnitudes[0], 5.0, 1e-9, "DC bin");
        for (i, m) in spec.magnitudes.iter().enumerate().skip(1) {
            assert!(*m < 1e-9, "bin {i} of a constant is {m}");
        }
    }

    #[test]
    fn a_spectrum_needs_a_ring_a_timebase_and_a_timestep() {
        let mut s = windowed_scope(4);
        assert!(s.spectrum(1, 5e-6).is_none(), "there is only one plot");
        assert!(
            s.spectrum(0, 0.0).is_none(),
            "no timestep, no frequency axis"
        );
        assert!(s.spectrum(0, -1.0).is_none());
        s.set_speed(64, 0.0);
        s.speed = 0; // a scope that has never been given a timebase
        assert!(s.spectrum(0, 5e-6).is_none());
    }

    // ---- X-Y -------------------------------------------------------------

    /// A volts plot and an amps plot, both visible.
    fn scope_with_two_plots() -> Scope {
        let mut s = Scope::new();
        s.plots
            .push(ScopePlot::with_value(Some(0), UNITS_V, VAL_VOLTAGE, 1.0));
        s.plots
            .push(ScopePlot::with_value(Some(0), UNITS_A, VAL_CURRENT, 1.0));
        s.set_flags(FLAG_SHOW_V | FLAG_SHOW_I);
        s
    }

    #[test]
    fn two_quadrature_sines_trace_a_circle() {
        let mut s = scope_with_two_plots();
        s.set_rect(0, 0, 64, 40, 0.0);
        s.set_plot_2d(true);
        for k in 0..180 {
            let a = 2.0 * std::f64::consts::PI * k as f64 / 180.0;
            s.xy_push(a.cos(), a.sin());
        }
        assert_eq!(s.xy_pair_count(), 180);
        let mut pts = Vec::new();
        s.xy_points(&mut pts);
        assert_eq!(pts.len(), 360);
        for p in pts.chunks(2) {
            // x = cos, y = sin: every point is exactly one unit from the origin.
            let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
            assert_close(r, 1.0, 1e-9, "radius");
        }
        // Oldest first: the first pair pushed is 0° and the last is 358°.
        assert_close(pts[0], 1.0, 1e-12, "first x");
        assert!(pts[1].abs() < 1e-12, "first y");
        // 180 samples of 2° end at 358°.
        let last = 2.0 * std::f64::consts::PI * 179.0 / 180.0;
        assert_close(pts[358], last.cos(), 1e-12, "last x");
        assert_close(pts[359], last.sin(), 1e-12, "last y");
        assert!(
            pts[358] < 1.0,
            "the trace stops one step short of a full turn"
        );
        // The volts range started at the constructor's 0.5 and had to double
        // once to cover a unit circle; the amps range already covered it.
        assert_eq!(s.xy_scales(), (1.0, 1.0));
    }

    #[test]
    fn a_resize_a_speed_change_or_a_scale_change_clears_the_xy_ring() {
        let mut s = scope_with_two_plots();
        s.set_rect(0, 0, 64, 40, 0.0);
        let push = |s: &mut Scope| {
            for k in 0..5 {
                s.xy_push(0.0, k as f64 * 0.1);
            }
            assert_eq!(s.xy_pair_count(), 5);
        };

        push(&mut s);
        s.set_speed(2, 0.0);
        assert_eq!(s.xy_pair_count(), 0, "a timebase change clears the trace");

        push(&mut s);
        s.set_rect(0, 0, 129, 40, 0.0);
        assert_eq!(s.xy_pair_count(), 0, "a width change resizes and clears");

        // A height-only change is not a resize, exactly as in the original:
        // only the width feeds the ring.
        push(&mut s);
        s.set_rect(0, 0, 129, 80, 0.0);
        assert_eq!(s.xy_pair_count(), 5, "a height change keeps the samples");

        s.set_manual_scale(true, true);
        assert_eq!(
            s.xy_pair_count(),
            0,
            "entering manual scale clears the trace"
        );

        push(&mut s);
        s.set_plot_2d(false);
        assert_eq!(s.xy_pair_count(), 0, "leaving 2D mode clears the trace");
    }

    #[test]
    fn xy_scales_report_the_scaled_range_grown_in_powers_of_two() {
        let mut s = scope_with_two_plots();
        assert_eq!(s.xy_scales(), (0.5, 1.0), "the constructor's ranges");
        s.xy_push(3.0, -2.5);
        // 0.5 → 4 in three doublings, 1.0 → 4 in two.
        assert_eq!(s.xy_scales(), (4.0, 4.0));
        // A point beyond the range doubles it again and wipes the trace, which
        // is `if (newscale) clear2dView()`.
        s.xy_push(0.0, 5.0);
        assert_eq!(s.xy_scales(), (4.0, 8.0));
        assert_eq!(s.xy_pair_count(), 1, "the wipe left only the newest point");
    }

    #[test]
    fn a_non_finite_pair_never_enters_the_ring() {
        let mut s = scope_with_two_plots();
        s.xy_push(f64::NAN, 1.0);
        s.xy_push(1.0, f64::INFINITY);
        assert_eq!(s.xy_pair_count(), 0);
    }

    // ---- setters ---------------------------------------------------------

    #[test]
    fn entering_manual_scale_seeds_a_round_value_for_every_plot() {
        let mut s = scope_with_two_plots();
        s.set_manual_scale(true, true);
        assert!(s.manual_scale());
        // Volts: `scale[V]` is 0.5, so 2*0.5/8 = 0.125 per division. The 1-2-5
        // ladder from MIN_MAN_SCALE (1e-9) runs 1e-9, 2e-9, 5e-9, 1e-8, …,
        // 1e-1, 2e-1, 5e-1, 1, so the first rung at or above 0.125125 is 0.2.
        assert_close(s.plots[0].man_scale, 0.2, 1e-9, "volts per division");
        // Amps: `scale[A]` is 1.0, so 0.25 per division — and 0.5 is the first
        // rung at or above 0.25025.
        assert_close(s.plots[1].man_scale, 0.5, 1e-9, "amps per division");
        for p in &s.plots {
            assert_eq!(p.man_v_position, 0, "a seeded plot starts centred");
            assert!(p.man_scale_set);
        }
        assert_eq!(s.xy_scales(), (0.2, 0.5), "the X-Y trace uses them too");
    }

    #[test]
    fn the_round_up_flag_keeps_the_raw_value_for_a_legacy_import() {
        let mut s = scope_with_two_plots();
        s.set_manual_scale(true, false);
        assert_close(s.plots[0].man_scale, 0.125, 1e-12, "volts per division");
        assert_close(s.plots[1].man_scale, 0.25, 1e-12, "amps per division");
    }

    #[test]
    fn a_manual_value_is_the_users_and_the_auto_range_is_not() {
        let mut s = scope_with_two_plots();
        s.set_manual_scale(true, true);
        s.set_manual_scale_value(0, 3.0);
        assert_close(s.plots[0].man_scale, 3.0, 1e-12, "the user's value");
        // Re-entering manual mode must not reseed over it...
        s.set_manual_scale(false, true);
        s.set_manual_scale(true, true);
        assert_close(s.plots[0].man_scale, 3.0, 1e-12, "still the user's value");
        // ...and the auto range for volts is untouched by any of it.
        assert_eq!(s.scale[UNITS_V as usize], 0.5);
        // The setter takes a *visible* index; there is no third visible plot.
        s.set_manual_scale_value(2, 9.0);
        assert_close(s.plots[1].man_scale, 0.5, 1e-12, "plot 1 is untouched");
    }

    #[test]
    fn the_manual_setters_address_visible_plots() {
        let mut s = four_plot_scope();
        // Volts and amps shown: visible plots are raw 0, 1 and 3.
        s.set_flags(FLAG_SHOW_V | FLAG_SHOW_I);
        assert_eq!(s.visible_plots(), vec![0, 1, 2, 3]);
        s.set_plot_position(1, -50.0);
        assert_eq!(s.plots[1].man_v_position, -50);
        assert_eq!(s.plots[0].man_v_position, 0);
        // The scrollbar only travels ±V_POSITION_STEPS.
        s.set_plot_position(1, 1e6);
        assert_eq!(s.plots[1].man_v_position, V_POSITION_STEPS);

        s.set_flags(FLAG_SHOW_V);
        assert_eq!(s.visible_plots(), vec![0, 2, 3]);
        // Visible plot 1 is now raw plot 2.
        s.set_plot_position(1, 25.0);
        assert_eq!(s.plots[2].man_v_position, 25);
        assert_eq!(
            s.plots[1].man_v_position, V_POSITION_STEPS,
            "raw 1 keeps its own value"
        );
    }

    #[test]
    fn ac_coupling_is_ignored_for_a_current_plot() {
        let mut s = scope_with_two_plots();
        s.set_plot_ac_coupled(0, true);
        assert!(s.plots[0].is_ac_coupled(), "volts can be AC coupled");
        s.set_plot_ac_coupled(1, true);
        assert!(
            !s.plots[1].is_ac_coupled(),
            "`setAcCoupled` forces the flag off for anything but volts"
        );
        // Out-of-range indices do nothing rather than panicking.
        s.set_plot_ac_coupled(7, true);
    }

    #[test]
    fn set_text_stores_the_caption_verbatim() {
        let mut s = small_scope();
        s.set_text("V(out) vs I(L1)");
        assert_eq!(s.text.as_deref(), Some("V(out) vs I(L1)"));
    }

    #[test]
    fn display_switching_sets_the_flags_and_clears_what_the_original_cleared() {
        let mut s = scope_with_two_plots();
        s.set_rect(0, 0, 64, 40, 0.0);
        s.set_speed(4, 0.0);

        // Into X-Y: 2D on, "plot x/y" on, graph reset.
        s.xy_push(0.5, 0.5);
        assert!(s.xy_pair_count() > 0);
        s.set_flag_with_effects(FLAG_PLOT_XY, true);
        assert!(s.plot_2d && s.plot_xy());
        assert_eq!(s.xy_pair_count(), 0, "the trace starts over");
        assert_eq!(s.visible_plots(), vec![0, 1], "2D mode shows the first two");

        // Out of it: the original's `showvvsi` always dropped "plot x/y".
        s.set_flag_with_effects(FLAG_PLOT2D, false);
        assert!(!s.plot_2d);
        assert!(!s.plot_xy());

        // A spectrum switch drops the cached transform when it goes off, so a
        // later ring size cannot be measured with a stale table.
        s.set_flag_with_effects(FLAG_SHOW_FFT, true);
        assert!(s.show_fft());
        assert!(s.spectrum(0, 5e-6).is_some());
        s.set_flag_with_effects(FLAG_SHOW_FFT, false);
        assert!(!s.show_fft());
        assert!(s.fft.is_none());
    }

    #[test]
    fn entering_manual_mode_through_the_flag_seeds_the_same_values() {
        let mut s = scope_with_two_plots();
        s.set_flag_with_effects(FLAG_MAN_SCALE, true);
        assert!(s.manual_scale());
        assert_close(s.plots[0].man_scale, 0.2, 1e-9, "volts per division");
        assert_close(s.plots[1].man_scale, 0.5, 1e-9, "amps per division");
        s.set_flag_with_effects(FLAG_MAN_SCALE, false);
        assert!(!s.manual_scale());
    }

    #[test]
    fn max_scale_clears_the_negative_flag_and_zooms_out_in_2d_mode() {
        let mut s = scope_with_two_plots();
        s.show_negative = true;
        s.set_flag_with_effects(FLAG_MAX_SCALE, true);
        assert!(s.max_scale());
        assert!(!s.show_negative);

        // In X-Y mode the original's `maxScale()` never touched the flag: it
        // shrank every range by 1e-8 instead, which is how a trace that has run
        // off the panel is brought back.
        s.set_flag_with_effects(FLAG_PLOT_XY, true);
        let before = (s.scale_x, s.scale_y, s.scale[UNITS_V as usize]);
        s.set_flag_with_effects(FLAG_MAX_SCALE, true);
        assert_eq!(
            (s.scale_x, s.scale_y, s.scale[UNITS_V as usize]),
            (before.0 * 1e-8, before.1 * 1e-8, before.2 * 1e-8)
        );
    }

    #[test]
    fn show_negative_latches_once_the_window_goes_negative() {
        let mut s = grid_scope(1);
        s.plots[0].min_values.iter_mut().for_each(|v| *v = 0.0);
        s.plots[0].max_values.iter_mut().for_each(|v| *v = 0.5);
        s.scale[UNITS_V as usize] = 1.0;
        s.advance_auto_scale();
        assert!(
            !s.show_negative,
            "a positive-only signal keeps zero at the bottom"
        );

        s.plots[0].min_values.iter_mut().for_each(|v| *v = -0.5);
        s.advance_auto_scale();
        assert!(s.show_negative, "one dip below -0.05*scale moves zero");

        // It stays moved even after the signal goes positive again, and only a
        // graph reset clears it.
        s.plots[0].min_values.iter_mut().for_each(|v| *v = 0.0);
        s.advance_auto_scale();
        assert!(s.show_negative, "the original's flag was sticky");
        s.reset_graph();
        assert!(!s.show_negative);
    }

    #[test]
    fn next_highest_scale_walks_the_one_two_five_ladder() {
        // The ladder is MIN_MAN_SCALE times the repeating 2, 2.5, 2 — i.e. a
        // decade per three rungs, with a 2 and a 5 inside each decade.
        assert_close(
            next_highest_scale(1e-12),
            MIN_MAN_SCALE,
            1e-9,
            "below the floor",
        );
        assert_close(
            next_highest_scale(1e-9),
            2e-9,
            1e-9,
            "the 0.1% nudge steps up",
        );
        assert_close(next_highest_scale(0.11), 0.2, 1e-9, "between rungs");
        assert_close(
            next_highest_scale(0.2),
            0.5,
            1e-9,
            "on a rung, also steps up",
        );
        assert_close(next_highest_scale(0.0), MIN_MAN_SCALE, 1e-9, "no target");
        assert_close(next_highest_scale(-1.0), MIN_MAN_SCALE, 1e-9, "negative");
    }

    #[test]
    fn combine_all_merges_visible_plots_into_one_scope_with_distinct_colors() {
        let mut sim = crate::sim::Simulator::new();
        let text = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
v 0 48 0 0 0 1 40 5 0 0 0.5
g 0 48 0 64 0
r 0 0 64 0 0 1000
c 64 0 64 48 0 0.000005 0
w 64 48 0 48 0
o 2 64 0 4099 5 0.01 0 2 2 3
o 3 64 0 4099 5 0.01 1 2 3 3
";
        crate::parse::read_circuit(&mut sim, text, crate::sim::RC_NO_CENTER);
        sim.analyze_circuit();
        assert_eq!(sim.scopes.len(), 2);

        sim.combine_all_scopes();
        assert_eq!(sim.scopes.len(), 1);
        assert_eq!(sim.scopes[0].position, 0);
        // Each input scope had 2 visible plots (V + I) -> 4 plots combined.
        assert_eq!(sim.scopes[0].plots.len(), 4);
        assert_eq!(sim.scopes[0].plots[0].elm, Some(2));
        assert_eq!(sim.scopes[0].plots[1].elm, Some(2));
        assert_eq!(sim.scopes[0].plots[2].elm, Some(3));
        assert_eq!(sim.scopes[0].plots[3].elm, Some(3));
        // Second voltage plot gets a distinct colour from the first.
        assert_ne!(sim.scopes[0].plots[0].color, sim.scopes[0].plots[2].color);
        assert_ne!(sim.scopes[0].plots[1].color, sim.scopes[0].plots[3].color);
    }

    #[test]
    fn separate_all_splits_combined_scope_and_pairs_v_and_i_per_element() {
        let mut sim = crate::sim::Simulator::new();
        let text = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
v 0 48 0 0 0 1 40 5 0 0 0.5
g 0 48 0 64 0
r 0 0 64 0 0 1000
c 64 0 64 48 0 0.000005 0
w 64 48 0 48 0
o 2 64 0 4099 5 0.01 0 2 2 3
o 3 64 0 4099 5 0.01 1 2 3 3
";
        crate::parse::read_circuit(&mut sim, text, crate::sim::RC_NO_CENTER);
        sim.analyze_circuit();

        sim.combine_all_scopes();
        assert_eq!(sim.scopes.len(), 1);

        sim.separate_all_scopes();
        // Adjacent (V, I) for the same resistor and capacitor re-pair into 2 scopes.
        assert_eq!(sim.scopes.len(), 2);
        assert_eq!(sim.scopes[0].position, 0);
        assert_eq!(sim.scopes[1].position, 1);
        assert_eq!(sim.scopes[0].plots.len(), 2);
        assert_eq!(sim.scopes[0].plots[0].elm, Some(2));
        assert_eq!(sim.scopes[0].plots[0].value, VAL_VOLTAGE);
        assert_eq!(sim.scopes[0].plots[1].value, VAL_CURRENT);
        assert_eq!(sim.scopes[1].plots.len(), 2);
        assert_eq!(sim.scopes[1].plots[0].elm, Some(3));
        assert_eq!(sim.scopes[1].speed, 64);

        // Save/reload round-trip succeeds cleanly.
        let dumped = crate::parse::dump_circuit(&sim);
        let mut reloaded = crate::sim::Simulator::new();
        crate::parse::read_circuit(&mut reloaded, &dumped, crate::sim::RC_NO_CENTER);
        assert_eq!(reloaded.scopes.len(), 2);
    }

    #[test]
    fn separate_does_not_attach_current_plot_to_probe_or_output() {
        let mut sim = crate::sim::Simulator::new();
        let text = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
v 0 48 0 0 0 0 40 5 0 0 0.5
g 0 48 0 64 0
r 0 0 64 0 0 1000
O 64 0 96 0 1
w 64 0 64 48 0
w 64 48 0 48 0
o 2 64 0 4099 5 0.01 0 2 2 3
o 3 64 0 4098 5 0.01 1 1
";
        crate::parse::read_circuit(&mut sim, text, crate::sim::RC_NO_CENTER);
        sim.analyze_circuit();
        sim.combine_all_scopes();
        assert_eq!(sim.scopes.len(), 1);
        assert_eq!(sim.scopes[0].plots.len(), 3);

        sim.separate_all_scopes();
        assert_eq!(sim.scopes.len(), 2);
        assert_eq!(sim.scopes[0].plots.len(), 2, "resistor gets V + I");
        assert_eq!(sim.scopes[1].plots.len(), 1, "OutputElm gets V only");
    }

    #[test]
    fn combine_and_separate_handle_empty_and_single_scope_safely() {
        let mut sim = crate::sim::Simulator::new();
        sim.combine_all_scopes();
        sim.separate_all_scopes();
        assert!(sim.scopes.is_empty());

        let text = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
v 0 48 0 0 0 0 40 5 0 0 0.5
g 0 48 0 64 0
r 0 0 64 0 0 1000
w 64 0 64 48 0
w 64 48 0 48 0
o 2 64 0 4099 5 0.01 0 2 2 3
";
        crate::parse::read_circuit(&mut sim, text, crate::sim::RC_NO_CENTER);
        sim.combine_all_scopes();
        assert_eq!(sim.scopes.len(), 1);
        assert_eq!(sim.scopes[0].plots.len(), 2);
    }
}

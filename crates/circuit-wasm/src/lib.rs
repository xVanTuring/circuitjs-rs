// SPDX-License-Identifier: GPL-2.0-or-later
//! WebAssembly bindings for the CircuitJS1 core.
//!
//! This is a derivative work of CircuitJS1 (Copyright (C) Paul Falstad and
//! Iain Sharp), which is GPL-2.0-or-later.
//!
//! ## What this crate is
//!
//! [`Sim`] is the whole API a browser needs: load and dump a circuit, run it,
//! render one frame as a command stream, and forward pointer and keyboard
//! input. Everything it does is implemented in [`session`], which has no wasm
//! dependency at all, so the interesting half of the binding is testable with
//! `cargo test -p circuit-wasm` on the host. All this module adds is
//! marshalling: `Vec<f64>` in and out, strings, and the one thing only the
//! browser can answer — how wide a string is in the UI's font.
//!
//! ## Rendering contract
//!
//! `render(measure)` returns a flat `Float64Array` of drawing commands
//! ([`circuit_core::draw::op`] is the opcode table) and fills the text table
//! returned by `texts()`, which is joined with `\u001f`. The caller draws with
//! its own canvas API; the core never touches a platform surface.
//!
//! The `measure` callback is called as `measure(text, sizePx, bold) -> number`
//! and must return the advance width in the same units as the coordinates
//! (CSS pixels, at the canvas transform the command stream assumes). Its
//! answers are cached across frames, keyed by `(text, size, bold)`, because
//! each miss is a call into JavaScript: without the cache a plausible circuit
//! crosses the boundary thousands of times per frame. The cache is only
//! invalidated when it grows past a bound, so a front-end that changes its font
//! mid-session must call `render` with a fresh `Sim` — or simply not change the
//! font, which is what the original did.

use wasm_bindgen::prelude::*;

mod input;
mod json;
// Only the wasm build measures text through JavaScript; on the host the module
// is exercised by its own tests.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod metrics;
mod options;
mod session;
mod setup;

pub use input::{MOD_ALT, MOD_CTRL, MOD_MIDDLE, MOD_SHIFT};
pub use session::{iteration_budget, Session};

#[cfg(target_arch = "wasm32")]
use circuit_core::draw::TextMetrics;
#[cfg(target_arch = "wasm32")]
use metrics::MetricsCache;

/// Paths that may hold the original Java checkout, for the host tests that
/// compare against its bundled data files.
#[cfg(test)]
pub(crate) fn reference_roots() -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    if let Ok(dir) = std::env::var("CIRCUITJS1_DIR") {
        v.push(std::path::PathBuf::from(dir));
    }
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for up in ["../..", "../../..", "../../../.."] {
        v.push(manifest.join(up).join("circuitjs1"));
    }
    v
}

/// Text measurement through the caller's JavaScript function, with a cache.
#[cfg(target_arch = "wasm32")]
struct JsMetrics<'a> {
    measure: &'a js_sys::Function,
    cache: &'a mut MetricsCache,
}

#[cfg(target_arch = "wasm32")]
impl TextMetrics for JsMetrics<'_> {
    fn measure(&mut self, text: &str, size_px: f64, bold: bool) -> f64 {
        if let Some(w) = self.cache.get(text, size_px, bold) {
            return w;
        }
        let width = self
            .measure
            .call3(
                &JsValue::NULL,
                &JsValue::from_str(text),
                &JsValue::from_f64(size_px),
                &JsValue::from_bool(bold),
            )
            // A JS exception here would otherwise unwind through the renderer;
            // a zero-width label is a better failure than a broken frame.
            .ok()
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        self.cache.insert(text, size_px, bold, width);
        width
    }
}

/// The simulator, as a JavaScript class.
///
/// One `Sim` is one document plus its view and editor state, as a browser tab
/// would have. `free()` (or `Symbol.dispose`) releases it.
#[wasm_bindgen]
pub struct Sim {
    s: Session,
    #[cfg(target_arch = "wasm32")]
    metrics: MetricsCache,
}

#[wasm_bindgen]
impl Sim {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Sim {
        Sim {
            s: Session::new(),
            #[cfg(target_arch = "wasm32")]
            metrics: MetricsCache::default(),
        }
    }

    /// The core version this build was made from.
    #[wasm_bindgen(js_name = version)]
    pub fn version() -> String {
        circuit_core::VERSION.to_string()
    }

    // -----------------------------------------------------------------
    // Document
    // -----------------------------------------------------------------

    /// Load a circuit in the CircuitJS1 text format.
    ///
    /// Returns the number of element lines the parser did not understand — 0
    /// means the whole document was recognised. Dump types that have not been
    /// ported are skipped rather than refused, so a nonzero count is a coverage
    /// report, not an error.
    #[wasm_bindgen(js_name = load)]
    pub fn load(&mut self, text: &str) -> usize {
        self.s.load(text)
    }

    #[wasm_bindgen(js_name = dump)]
    pub fn dump(&self) -> String {
        self.s.dump()
    }

    #[wasm_bindgen(js_name = title)]
    pub fn title(&self) -> String {
        self.s.title()
    }

    #[wasm_bindgen(js_name = setTitle)]
    pub fn set_title(&mut self, t: &str) {
        self.s.set_title(t);
    }

    /// A stable identifier for sharing; currently the document dump.
    #[wasm_bindgen(js_name = circuitId)]
    pub fn circuit_id(&self) -> String {
        self.s.circuit_id()
    }

    // -----------------------------------------------------------------
    // Example-circuit menu
    // -----------------------------------------------------------------

    /// Parse `setuplist.txt` into JSON: a flat array of
    /// `{kind, label, file, depth}` where `kind` is `menu`, `item` or
    /// `default`. Nesting is expressed by `depth`; `default` marks the entry
    /// the original opened on start-up.
    #[wasm_bindgen(js_name = setSetupList)]
    pub fn set_setup_list(&self, text: &str) -> String {
        Session::setup_list(text)
    }

    // -----------------------------------------------------------------
    // Options
    // -----------------------------------------------------------------

    /// The value of a named option, or 0 for a name that is not supported.
    #[wasm_bindgen(js_name = option)]
    pub fn option(&self, name: &str) -> f64 {
        self.s.option(name)
    }

    /// Set a named option; false if the name is unknown or the value is one the
    /// option cannot hold.
    #[wasm_bindgen(js_name = setOption)]
    pub fn set_option(&mut self, name: &str, v: f64) -> bool {
        self.s.set_option(name, v)
    }

    /// JSON array of the option names [`Sim::option`] and
    /// [`Sim::set_option`] accept.
    #[wasm_bindgen(js_name = optionNames)]
    pub fn option_names(&self) -> String {
        Session::option_names()
    }

    // -----------------------------------------------------------------
    // Running
    // -----------------------------------------------------------------

    /// Advance the simulation by the wall-clock time this frame took.
    ///
    /// The original ran `160 * iterCount` iterations per second, so passing the
    /// frame's elapsed milliseconds reproduces the same simulation speed at any
    /// frame rate. Safe to call every frame; the result is analysed first if
    /// the document changed. While the simulator is paused this only refreshes
    /// the analysis.
    #[wasm_bindgen(js_name = run)]
    pub fn run(&mut self, elapsed_ms: f64) {
        self.s.run(elapsed_ms);
    }

    /// `run` for the animation loop: gives up on the rest of the frame's
    /// steps once they have taken 100 ms of wall-clock time, so a machine that
    /// cannot keep up slows the simulation down instead of freezing the page.
    /// `run` stays exact for callers that need a known number of steps.
    #[wasm_bindgen(js_name = runFrame)]
    pub fn run_frame(&mut self, elapsed_ms: f64) {
        self.s.run_frame(elapsed_ms, &mut js_sys::Date::now);
    }

    #[wasm_bindgen(js_name = setRunning)]
    pub fn set_running(&mut self, r: bool) {
        self.s.set_running(r);
    }

    #[wasm_bindgen(js_name = running)]
    pub fn running(&self) -> bool {
        self.s.running()
    }

    #[wasm_bindgen(js_name = reset)]
    pub fn reset(&mut self) {
        self.s.reset();
    }

    #[wasm_bindgen(js_name = time)]
    pub fn time(&self) -> f64 {
        self.s.time()
    }

    #[wasm_bindgen(js_name = timeStep)]
    pub fn time_step(&self) -> f64 {
        self.s.time_step()
    }

    /// The message the simulator stopped with, or `""`.
    #[wasm_bindgen(js_name = stopMessage)]
    pub fn stop_message(&self) -> String {
        self.s.stop_message()
    }

    /// The number of outer iterations the simulator has run.
    ///
    /// Returned as a float because the JavaScript API is numeric; a step count
    /// is exact well past any plausible session length.
    #[wasm_bindgen(js_name = steps)]
    pub fn steps(&self) -> f64 {
        self.s.steps() as f64
    }

    // -----------------------------------------------------------------
    // View and rendering
    // -----------------------------------------------------------------

    #[wasm_bindgen(js_name = setViewport)]
    pub fn set_viewport(&mut self, w: f64, h: f64) {
        self.s.set_viewport(w, h);
    }

    /// Build one frame's drawing commands.
    ///
    /// `measure(text, sizePx, bold)` measures a string in the font the caller
    /// will draw with. The result is the command stream; the strings it refers
    /// to are in [`Sim::texts`].
    #[wasm_bindgen(js_name = render)]
    pub fn render(&mut self, measure: &js_sys::Function) -> Vec<f64> {
        #[cfg(target_arch = "wasm32")]
        {
            let mut m = JsMetrics {
                measure,
                cache: &mut self.metrics,
            };
            self.s.render(&mut m)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Host builds have no JavaScript; this path exists so the whole
            // crate (and therefore the binding surface) compiles for
            // `cargo test`. The tests drive `Session::render` directly.
            let _ = measure;
            let mut m = circuit_core::draw::ApproxTextMetrics;
            self.s.render(&mut m)
        }
    }

    /// The string table of the last frame, `\u001f`-joined.
    #[wasm_bindgen(js_name = texts)]
    pub fn texts(&self) -> String {
        self.s.texts()
    }

    /// The view transform as `[a, b, c, d, e, f]`, ready for
    /// `CanvasRenderingContext2D.setTransform`.
    #[wasm_bindgen(js_name = view)]
    pub fn view(&self) -> Vec<f64> {
        self.s.view().to_vec()
    }

    #[wasm_bindgen(js_name = pan)]
    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.s.pan(dx, dy);
    }

    /// Zoom by a relative factor about a screen point.
    #[wasm_bindgen(js_name = zoom)]
    pub fn zoom(&mut self, factor: f64, screen_x: f64, screen_y: f64) {
        self.s.zoom(factor, screen_x, screen_y);
    }

    /// Frame the whole circuit in the viewport.
    #[wasm_bindgen(js_name = zoomToFit)]
    pub fn zoom_to_fit(&mut self) {
        self.s.zoom_to_fit();
    }

    /// Screen → circuit coordinates.
    #[wasm_bindgen(js_name = toCircuit)]
    pub fn to_circuit(&self, screen_x: f64, screen_y: f64) -> Vec<f64> {
        self.s.to_circuit(screen_x, screen_y).to_vec()
    }

    /// Posts to draw, as x,y pairs.
    #[wasm_bindgen(js_name = posts)]
    pub fn posts(&self) -> Vec<f64> {
        self.s.posts()
    }

    /// Posts that are only connected on one side but sit inside another
    /// element, as x,y pairs.
    #[wasm_bindgen(js_name = badPosts)]
    pub fn bad_posts(&self) -> Vec<f64> {
        self.s.bad_posts()
    }

    // -----------------------------------------------------------------
    // Interaction
    // -----------------------------------------------------------------

    #[wasm_bindgen(js_name = mouseMove)]
    pub fn mouse_move(&mut self, x: f64, y: f64) {
        self.s.mouse_move(x, y);
    }

    /// Press the pointer at a screen position. `mods` is a bitmask: 1 shift,
    /// 2 ctrl-or-meta, 4 alt, 8 middle button.
    #[wasm_bindgen(js_name = mouseDown)]
    pub fn mouse_down(&mut self, x: f64, y: f64, mods: u32) {
        self.s.mouse_down(x, y, mods);
    }

    #[wasm_bindgen(js_name = mouseDrag)]
    pub fn mouse_drag(&mut self, x: f64, y: f64) {
        self.s.mouse_drag(x, y);
    }

    #[wasm_bindgen(js_name = mouseUp)]
    pub fn mouse_up(&mut self, x: f64, y: f64) {
        self.s.mouse_up(x, y);
    }

    /// A wheel event: over a passive part it steps that part's value, anywhere
    /// else it zooms about the pointer.
    #[wasm_bindgen(js_name = wheel)]
    pub fn wheel(&mut self, delta: f64, x: f64, y: f64) {
        self.s.wheel(delta, x, y);
    }

    /// A key press. Returns whether the key was consumed.
    #[wasm_bindgen(js_name = key)]
    pub fn key(&mut self, k: &str, mods: u32) -> bool {
        self.s.key(k, mods)
    }

    /// The element under the pointer, or -1.
    #[wasm_bindgen(js_name = mouseElm)]
    pub fn mouse_elm(&self) -> i32 {
        self.s.mouse_elm()
    }

    #[wasm_bindgen(js_name = mouseMode)]
    pub fn mouse_mode(&self) -> String {
        self.s.mouse_mode()
    }

    #[wasm_bindgen(js_name = setMouseMode)]
    pub fn set_mouse_mode(&mut self, mode: &str) -> bool {
        self.s.set_mouse_mode(mode)
    }

    /// Arm the next click to create an element of this class. False when the
    /// class name is not one the core can build.
    #[wasm_bindgen(js_name = isEditable)]
    pub fn is_editable(&self) -> bool {
        self.s.is_editable()
    }

    #[wasm_bindgen(js_name = setEditable)]
    pub fn set_editable(&mut self, on: bool) {
        self.s.set_editable(on);
    }

    #[wasm_bindgen(js_name = startAdd)]
    pub fn start_add(&mut self, class_name: &str) -> bool {
        self.s.start_add(class_name)
    }

    #[wasm_bindgen(js_name = selectAll)]
    pub fn select_all(&mut self) {
        self.s.select_all();
    }

    #[wasm_bindgen(js_name = clearSelection)]
    pub fn clear_selection(&mut self) {
        self.s.clear_selection();
    }

    /// Select one element by index; `additive` keeps the existing selection.
    ///
    /// A context menu needs this: its commands act on the selection *and* the
    /// element under the pointer, and selecting is also how a panel points at the
    /// element it is describing without inventing a second highlight.
    #[wasm_bindgen(js_name = selectElement)]
    pub fn select_element(&mut self, index: usize, additive: bool) {
        self.s.select_element(index, additive);
    }

    #[wasm_bindgen(js_name = deleteSelection)]
    pub fn delete_selection(&mut self) {
        self.s.delete_selection();
    }

    #[wasm_bindgen(js_name = copy)]
    pub fn copy(&mut self) {
        self.s.copy();
    }

    #[wasm_bindgen(js_name = cut)]
    pub fn cut(&mut self) {
        self.s.cut();
    }

    #[wasm_bindgen(js_name = paste)]
    pub fn paste(&mut self) {
        self.s.paste();
    }

    #[wasm_bindgen(js_name = duplicate)]
    pub fn duplicate(&mut self) {
        self.s.duplicate();
    }

    #[wasm_bindgen(js_name = undo)]
    pub fn undo(&mut self) -> bool {
        self.s.undo()
    }

    #[wasm_bindgen(js_name = redo)]
    pub fn redo(&mut self) -> bool {
        self.s.redo()
    }

    #[wasm_bindgen(js_name = canUndo)]
    pub fn can_undo(&self) -> bool {
        self.s.can_undo()
    }

    #[wasm_bindgen(js_name = canRedo)]
    pub fn can_redo(&self) -> bool {
        self.s.can_redo()
    }

    #[wasm_bindgen(js_name = pushUndo)]
    pub fn push_undo(&mut self) {
        self.s.push_undo();
    }

    // -----------------------------------------------------------------
    // Queries for the UI
    // -----------------------------------------------------------------

    #[wasm_bindgen(js_name = elementCount)]
    pub fn element_count(&self) -> usize {
        self.s.element_count()
    }

    /// JSON for one element, or `null` when the index is out of range.
    #[wasm_bindgen(js_name = elementInfo)]
    pub fn element_info(&self, i: usize) -> String {
        self.s.element_info(i)
    }

    /// JSON array of the element's edit rows; `[]` when the index is out of
    /// range or the element has no editable properties.
    #[wasm_bindgen(js_name = editRows)]
    pub fn edit_rows(&self, i: usize) -> String {
        self.s.edit_rows(i)
    }

    /// JSON describing one element's live measurement — the reading a probe,
    /// test point, ammeter, data recorder, stop trigger or logic input/output
    /// shows right now — or the literal `"null"` when the element measures
    /// nothing (including an out-of-range index).
    ///
    /// The shape is
    /// `{"elm":i,"kind":"Probe","label":"V","x":..,"y":..,"bbox":[x1,y1,w,h],
    /// "rows":[{"name":"Value","value":5,"unit":"V","text":"5 V"}, ...]}`,
    /// with the headline reading first. `kind` is a stable ASCII name, `label`
    /// a short description for a panel header, and `bbox` the element's
    /// rectangle so the panel can highlight what it is describing.
    #[wasm_bindgen(js_name = measurementInfo)]
    pub fn measurement_info(&self, i: usize) -> String {
        self.s.measurement_info(i)
    }

    /// The text a data recorder would download — a header line carrying the
    /// simulator's timestep followed by one sample per line — or `""` when the
    /// element is not a data recorder.
    #[wasm_bindgen(js_name = dataRecorderText)]
    pub fn data_recorder_text(&self, i: usize) -> String {
        self.s.data_recorder_text(i)
    }

    /// Write one numeric, checkbox, choice, or button edit row.
    #[wasm_bindgen(js_name = setEditValue)]
    pub fn set_edit_value(&mut self, i: usize, row: usize, value: f64) -> bool {
        self.s.set_edit_value(i, row, value)
    }

    /// Write one text or textarea edit row (such as a `TextElm`'s label, a
    /// controlled source's expression, or a ROM's contents). Returns `false`
    /// when the index or row is out of range or is not a text row.
    #[wasm_bindgen(js_name = setEditText)]
    pub fn set_edit_text(&mut self, i: usize, row: usize, text: &str) -> bool {
        self.s.set_edit_text(i, row, text)
    }

    /// The info panel text, one entry per line.
    #[wasm_bindgen(js_name = infoLines)]
    pub fn info_lines(&self) -> String {
        self.s.info_lines()
    }

    // -----------------------------------------------------------------
    // Arduino (firmware elements)
    // -----------------------------------------------------------------

    /// Load Intel HEX firmware into the element at `i`, replacing whatever it
    /// ran before. Returns the error to show the user, or `undefined` when the
    /// upload succeeded.
    #[wasm_bindgen(js_name = uploadArduinoHex)]
    pub fn upload_arduino_hex(&mut self, i: usize, hex: &str) -> Option<String> {
        self.s.upload_firmware_hex(i, hex).err()
    }

    /// Load a binary firmware image — an ESP32-C3 `.bin`, either the whole
    /// flash (`.ino.merged.bin`) or the application alone (`.ino.bin`) — into
    /// the element at `i`. Returns the error to show, or `undefined` on
    /// success.
    #[wasm_bindgen(js_name = uploadFirmwareBin)]
    pub fn upload_firmware_bin(&mut self, i: usize, bytes: &[u8]) -> Option<String> {
        self.s.upload_firmware_bin(i, bytes).err()
    }

    /// One line about the element's firmware — how many bytes, where they load
    /// and how many cycles have run — or `undefined` when it runs none.
    #[wasm_bindgen(js_name = arduinoFirmware)]
    pub fn arduino_firmware(&self, i: usize) -> Option<String> {
        self.s.firmware_info(i)
    }

    /// Drain the serial console of the firmware element at `i`: what the
    /// sketch has printed since the last call. `undefined` when the element
    /// runs no firmware, `""` when there is nothing new.
    ///
    /// A console panel calls this once a frame and appends what it gets.
    #[wasm_bindgen(js_name = takeArduinoSerial)]
    pub fn take_arduino_serial(&mut self, i: usize) -> Option<String> {
        self.s.take_arduino_serial(i)
    }

    /// Send text to the firmware element at `i`, where the sketch's
    /// `Serial.read` will find it. `false` when the index is out of range.
    #[wasm_bindgen(js_name = arduinoSerialInput)]
    pub fn arduino_serial_input(&mut self, i: usize, text: &str) -> bool {
        self.s.arduino_serial_input(i, text)
    }

    /// The firmware element's EEPROM as lowercase hex (2048 characters for an
    /// Uno), or `undefined` when it has none.
    #[wasm_bindgen(js_name = arduinoEepromHex)]
    pub fn arduino_eeprom_hex(&self, i: usize) -> Option<String> {
        self.s.eeprom_hex(i)
    }

    // -----------------------------------------------------------------
    // Scopes
    // -----------------------------------------------------------------

    /// How many docked scopes the document has (the `o` lines).
    #[wasm_bindgen(js_name = scopeCount)]
    pub fn scope_count(&self) -> usize {
        self.s.scope_count()
    }

    /// JSON for one scope, or `null` when the index is out of range.
    ///
    /// Read it **after** `setScopeLayout`, `setScopeSpeed` and
    /// `scopeAdvanceScale` of the frame: the layout sizes the ring, the timebase
    /// moves the sampling interval, and the auto-range step is what
    /// `scopeAdvanceScale` exists for. It carries `visiblePlots`, the raw plot
    /// indices the flags admit — the indices every `setScopePlot*` and
    /// `scopePickPlot` call takes.
    #[wasm_bindgen(js_name = scopeInfo)]
    pub fn scope_info(&self, i: usize) -> String {
        self.s.scope_info(i)
    }

    /// JSON array of the raw plot indices the scope's flags admit (the
    /// original's `calcVisiblePlots` order), or `null`.
    ///
    /// The per-plot setters take an index into this array; `scopePlotData`,
    /// `scopePlotStats` and `scopeSpectrum` take one into `scopeInfo`'s `plots`.
    ///
    /// # When to read it
    ///
    /// The scope read-outs all belong to the same per-frame sequence as
    /// `scopeInfo`: `setScopeLayout` (which sizes the ring), `setScopeSpeed`
    /// (which moves the sampling interval), `scopeAdvanceScale` (which is the
    /// original's `Scope.draw` pass and settles the auto range), and only then
    /// the queries. `scopeGridInfo` in particular reads the auto range and the
    /// zero-position flag that step updates, and `scopeSpectrum`/
    /// `scopeXyData` are sized by the layout.
    #[wasm_bindgen(js_name = scopeVisiblePlots)]
    pub fn scope_visible_plots(&self, i: usize) -> String {
        self.s.scope_visible_plots(i)
    }

    /// Seconds per scope column (`max_time_step * speed`).
    ///
    /// Read it after `setScopeSpeed`; the timebase is one of the two terms.
    #[wasm_bindgen(js_name = scopeSampleInterval)]
    pub fn scope_sample_interval(&self, i: usize) -> f64 {
        self.s.scope_sample_interval(i)
    }

    /// The simulation time a crosshair at `xPx` points at.
    ///
    /// `xPx` is in the same space as `scopeInfo`'s `rect` — the whole point of
    /// the crosshair is that the right edge reads "now" and the left edge "one
    /// window ago". The picking calls, by contrast, take coordinates relative to
    /// the rect's corner.
    #[wasm_bindgen(js_name = scopeTimeAt)]
    pub fn scope_time_at(&self, i: usize, x_px: f64) -> f64 {
        self.s.scope_time_at(i, x_px)
    }

    /// JSON with the scope's grid geometry
    /// (`{mid, max, mult, offset, width, height, gridStepX, plot}`), or `null`
    /// when nothing is visible.
    ///
    /// Read it after `setScopeLayout` and `scopeAdvanceScale`: the geometry is
    /// the auto range and the window's bounds, both of which that sequence
    /// settles. A value `v` is drawn at `(height - 1) / 2 - mult * (v + offset)`,
    /// and `gridStepX` is the seconds between vertical grid lines.
    #[wasm_bindgen(js_name = scopeGridInfo)]
    pub fn scope_grid_info(&self, i: usize) -> String {
        self.s.scope_grid_info(i)
    }

    /// The visible index of the trace under `(xPx, yPx)`, or -1.
    ///
    /// The coordinates are relative to the scope rect's corner.
    #[wasm_bindgen(js_name = scopePickPlot)]
    pub fn scope_pick_plot(&self, i: usize, x_px: f64, y_px: f64) -> i32 {
        self.s.scope_pick_plot(i, x_px, y_px)
    }

    /// One plot's spectrum magnitudes as a `Float64Array`, bins
    /// `0 .. scope_point_count/2`; empty when there is no spectrum.
    ///
    /// `plot` is a raw plot index; the original always transformed its first
    /// visible plot. Scaling (linear or log), colours and the axis labels are
    /// the caller's, so nothing but magnitudes crosses the boundary — pair it
    /// with `scopeSpectrumInfo` for `binHz`/`nyquistHz`.
    ///
    /// Read it after `setScopeLayout`: the number of bins is half the ring size,
    /// and the transform itself is cached between calls and only rebuilt when
    /// that size changes.
    #[wasm_bindgen(js_name = scopeSpectrum)]
    pub fn scope_spectrum(&mut self, i: usize, plot: usize) -> Vec<f64> {
        self.s.scope_spectrum(i, plot)
    }

    /// JSON describing one plot's spectrum
    /// (`{count, binHz, nyquistHz, units, scale}`), or `null`.
    ///
    /// `count` is how many magnitudes `scopeSpectrum` returns for the same
    /// arguments; `scale` is the scope's auto range for the plot's unit class.
    #[wasm_bindgen(js_name = scopeSpectrumInfo)]
    pub fn scope_spectrum_info(&mut self, i: usize, plot: usize) -> String {
        self.s.scope_spectrum_info(i, plot)
    }

    /// JSON describing the X-Y trace (`{count, scaleX, scaleY, manual}`), or
    /// `null`.
    #[wasm_bindgen(js_name = scopeXyInfo)]
    pub fn scope_xy_info(&self, i: usize) -> String {
        self.s.scope_xy_info(i)
    }

    /// The X-Y samples, oldest first, interleaved as `[x0, y0, x1, y1, ...]`.
    #[wasm_bindgen(js_name = scopeXyData)]
    pub fn scope_xy_data(&self, i: usize) -> Vec<f64> {
        self.s.scope_xy_data(i)
    }

    /// Set one visible plot's manual per-division scale.
    ///
    /// `plot` is a visible index (see `scopeInfo`'s `visiblePlots`). This clears
    /// the X-Y trace, as the original's `setManualScaleValue` did.
    #[wasm_bindgen(js_name = setScopePlotScale)]
    pub fn set_scope_plot_scale(&mut self, i: usize, plot: usize, per_div: f64) {
        self.s.set_scope_plot_scale(i, plot, per_div);
    }

    /// Move one visible plot up or down the panel, in `±200` units about the
    /// centre (`Scope::V_POSITION_STEPS`).
    #[wasm_bindgen(js_name = setScopePlotPosition)]
    pub fn set_scope_plot_position(&mut self, i: usize, plot: usize, v: f64) {
        self.s.set_scope_plot_position(i, plot, v);
    }

    /// AC-couple one visible plot. Only a voltage plot can be: on any other
    /// unit class the flag is cleared instead, as the original's
    /// `ScopePlot.setAcCoupled` did.
    #[wasm_bindgen(js_name = setScopePlotAc)]
    pub fn set_scope_plot_ac(&mut self, i: usize, plot: usize, on: bool) {
        self.s.set_scope_plot_ac(i, plot, on);
    }

    /// The caption drawn over the scope's trace.
    #[wasm_bindgen(js_name = setScopeText)]
    pub fn set_scope_text(&mut self, i: usize, text: &str) {
        self.s.set_scope_text(i, text);
    }

    /// Switch a scope between its display modes: `"time"`, `"fft"`, `"fftLog"`
    /// or `"xy"`.
    ///
    /// Each mode carries the side effects of the original's menu commands:
    /// leaving the spectrum drops the cached transform, and changing in or out
    /// of X-Y mode resets the graph — which is what empties the X-Y trace. An
    /// unknown mode is ignored.
    #[wasm_bindgen(js_name = setScopeDisplay)]
    pub fn set_scope_display(&mut self, i: usize, mode: &str) {
        self.s.set_scope_display(i, mode);
    }

    /// Set a flag **with** the side effects the original's menu commands had
    /// (entering manual scale seeds a per-division value for every plot that has
    /// none, leaving the spectrum drops the cached transform, the X-Y toggles
    /// reset the graph).
    ///
    /// `setScopeFlag` stays the raw bit write, which is what a caller replaying
    /// a file's flags wants.
    #[wasm_bindgen(js_name = setScopeFlagWithEffects)]
    pub fn set_scope_flag_with_effects(&mut self, i: usize, flag: i32, on: bool) {
        self.s.set_scope_flag_with_effects(i, flag, on);
    }

    /// Advance one scope's auto range for a frame that is about to be drawn.
    ///
    /// The original did this inside `Scope.draw`; a GUI that draws the strip
    /// must call it once per frame before reading `scopeInfo`, or a signal
    /// smaller than the scope's scale draws as a flat line at the middle.
    #[wasm_bindgen(js_name = scopeAdvanceScale)]
    pub fn scope_advance_scale(&mut self, i: usize) {
        self.s.scope_advance_scale(i);
    }

    /// One plot's visible samples as interleaved `[min0, max0, min1, max1, ...]`,
    /// oldest first, one pair per pixel column of the scope's width.
    #[wasm_bindgen(js_name = scopePlotData)]
    pub fn scope_plot_data(&self, i: usize, plot: usize) -> Vec<f64> {
        self.s.scope_plot_data(i, plot)
    }

    /// JSON for one plot's overlay statistics, or `null`.
    #[wasm_bindgen(js_name = scopePlotStats)]
    pub fn scope_plot_stats(&self, i: usize, plot: usize) -> String {
        self.s.scope_plot_stats(i, plot)
    }

    /// Tell the core how big the scope's plot area is, in the GUI's pixels.
    /// The ring buffer is resized to the smallest power of two covering `w`.
    #[wasm_bindgen(js_name = setScopeLayout)]
    pub fn set_scope_layout(&mut self, i: usize, x: i32, y: i32, w: i32, h: i32) {
        self.s.set_scope_layout(i, x, y, w, h);
    }

    /// Set or clear one `Scope::FLAG_*` bit.
    #[wasm_bindgen(js_name = setScopeFlag)]
    pub fn set_scope_flag(&mut self, i: usize, flag: i32, on: bool) {
        self.s.set_scope_flag(i, flag, on);
    }

    /// The timebase, in simulation timesteps per pixel (clamped to 1..=1024).
    #[wasm_bindgen(js_name = setScopeSpeed)]
    pub fn set_scope_speed(&mut self, i: usize, speed: i32) {
        self.s.set_scope_speed(i, speed);
    }

    /// Which column the scope occupies in the strip.
    #[wasm_bindgen(js_name = setScopePosition)]
    pub fn set_scope_position(&mut self, i: usize, position: i32) {
        self.s.set_scope_position(i, position);
    }

    /// Merge every docked scope's visible plots into one scope; returns the
    /// resulting scope count.
    #[wasm_bindgen(js_name = combineAllScopes)]
    pub fn combine_all_scopes(&mut self) -> usize {
        self.s.combine_all_scopes()
    }

    /// Split every docked scope's visible plots into separate scopes; returns
    /// the resulting scope count.
    #[wasm_bindgen(js_name = separateAllScopes)]
    pub fn separate_all_scopes(&mut self) -> usize {
        self.s.separate_all_scopes()
    }

    #[wasm_bindgen(js_name = setScopeSelected)]
    pub fn set_scope_selected(&mut self, i: usize, selected: bool) {
        self.s.set_scope_selected(i, selected);
    }

    /// The index of the selected scope, or -1.
    #[wasm_bindgen(js_name = scopeSelected)]
    pub fn scope_selected(&self) -> i32 {
        self.s.scope_selected()
    }
}

impl Default for Sim {
    fn default() -> Self {
        Self::new()
    }
}

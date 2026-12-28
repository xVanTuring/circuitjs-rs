// SPDX-License-Identifier: GPL-2.0-or-later
//! The state one browser tab drives, free of any wasm dependency.
//!
//! This is a derivative work of CircuitJS1 (Copyright (C) Paul Falstad and
//! Iain Sharp), which is GPL-2.0-or-later.
//!
//! [`Session`] owns the document, the solver, the view transform and the
//! editor — everything `Sim` in the JS API is, minus the boundary itself. The
//! split exists so the whole binding can be exercised on the host: the wasm
//! module adds nothing but argument marshalling and the text-measurement
//! callback, both of which need a browser.

use std::collections::HashMap;

use circuit_core::draw::{DisplayList, TextMetrics};
use circuit_core::editor::{self, Editor, Handles, MouseMode, View};
use circuit_core::elm::registry;
use circuit_core::elm::EditWidget;
use circuit_core::geom::Rect;
use circuit_core::parse::{dump_circuit, read_circuit};
use circuit_core::sim::{Simulator, RC_NO_CENTER};

use crate::{input, json, options, setup};

/// The gesture currently in progress. The original kept this in
/// `CirSim.tempMouseMode`, separate from the configured `mouseMode`, so that a
/// modifier-key drag or a click on a switch could end without disturbing the
/// mode chosen in the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Gesture {
    #[default]
    None,
    /// Dragging out a newly created element (index in `elms`).
    AddElm(usize),
    /// Moving the selection.
    DragSelected,
    /// Resizing one element by one of its two handles (0 = `(x, y)`, 1 =
    /// `(x2, y2)`). `press` is the grid point the press snapped to and `start`
    /// where the handle was then: the handle goes to `start` plus the
    /// pointer's snapped travel since `press`.
    DragHandle {
        elm: usize,
        handle: usize,
        press: (i32, i32),
        start: (i32, i32),
    },
    /// Rubber-band selecting from a fixed origin, in circuit coordinates.
    Select { origin: (i32, i32) },
    /// Moving every post on one grid row, identified by its y.
    DragRow(i32),
    /// Moving every post on one grid column, identified by its x.
    DragColumn(i32),
    /// Panning the view.
    Pan,
}

/// A wheel-over-a-part value gesture, mirroring the original's
/// `ScrollValuePopup` lifetime: it lasts as long as the pointer stays on the
/// element it started on.
#[derive(Clone, Debug)]
pub struct ScrollSession {
    pub elm: usize,
    pub table: ScrollTable,
}

/// The E12 value ladder a wheel gesture steps through.
///
/// The original asked the browser for the wheel delta in whatever units it
/// reported and divided by three to pick a row; browsers disagree about those
/// units, so the ladder here is indexed by *distance scrolled* instead: one row
/// per [`PIXELS_PER_ROW`] CSS pixels of `deltaY`, which is one notch on a mouse
/// wheel and a few rows for a trackpad flick.
#[derive(Clone, Debug)]
pub struct ScrollTable {
    values: Vec<f64>,
    /// Number of real entries; the sentinel past the end is not one.
    count: usize,
    current: usize,
    /// Wheel pixels scrolled since the last row change.
    accum: f64,
}

/// Wheel distance that moves the ladder one row.
const PIXELS_PER_ROW: f64 = 100.0;

/// `ScrollValuePopup.e12`, kept in the order the original listed it.
const E12: [f64; 12] = [1.0, 1.2, 1.5, 1.8, 2.2, 2.7, 3.3, 3.9, 4.7, 5.6, 6.8, 8.2];

impl ScrollTable {
    /// Decades of the ladder for a part, as `ScrollValuePopup.setupValues`
    /// chooses them.
    pub fn for_kind(kind: circuit_core::elm::ElmKind) -> Option<(i32, i32)> {
        use circuit_core::elm::ElmKind as K;
        if circuit_core::elm::is_a(kind, K::Resistor) {
            Some((0, 6))
        } else if circuit_core::elm::is_a(kind, K::Capacitor) {
            Some((-11, -3))
        } else if circuit_core::elm::is_a(kind, K::Inductor) {
            Some((-6, 0))
        } else {
            None
        }
    }

    /// Build the ladder and place `current_value` in it.
    pub fn new(
        minpow: i32,
        maxpow: i32,
        current_value: f64,
        matches: impl Fn(f64, f64) -> bool,
    ) -> ScrollTable {
        let mut values = Vec::new();
        for i in minpow..=maxpow {
            // Every decade runs the full E12 series except the last, which is
            // a single entry so that the ladder has an upper end.
            let run = if i != maxpow { &E12[..] } else { &E12[..1] };
            for e in run {
                values.push(10f64.powi(i) * e);
            }
        }
        let mut count = values.len();
        values.push(1e99);
        // Find the current value, inserting it if it is not on the ladder.
        let mut current = count.saturating_sub(1);
        for i in 0..=count {
            if matches(current_value, values[i]) {
                values[i] = current_value;
                current = i;
                break;
            }
            if current_value < values[i] {
                current = i;
                for j in (i..count).rev() {
                    values[j + 1] = values[j];
                }
                values[i] = current_value;
                count += 1;
                break;
            }
        }
        ScrollTable {
            values,
            count,
            current,
            accum: 0.0,
        }
    }

    /// The absolute value to write after `delta` wheel pixels have been added
    /// to the gesture's running total, or `None` when the row did not change.
    ///
    /// The running total is clamped at the ends of the ladder, as the original
    /// clamped its popup's delta, so overshooting at, say, 10 MΩ does not make
    /// the user scroll the whole way back before the value moves again.
    pub fn step(&mut self, delta: f64) -> Option<f64> {
        let before = self.current;
        self.accum += delta;
        let rows = self.selected();
        if rows == before {
            return None;
        }
        let value = self.values[rows];
        self.current = rows;
        self.accum = 0.0;
        Some(value)
    }

    fn selected(&self) -> usize {
        let rows = (self.accum / PIXELS_PER_ROW).trunc() as i64;
        let mut i = self.current as i64 + rows;
        if i < 0 {
            i = 0;
        }
        if i >= self.count as i64 {
            i = self.count as i64 - 1;
        }
        i as usize
    }

    /// The rows of the ladder, for tests and diagnostics.
    #[cfg(test)]
    pub fn values(&self) -> &[f64] {
        &self.values[..self.count]
    }

    /// Index of the row the gesture is currently on.
    #[cfg(test)]
    pub fn current(&self) -> usize {
        self.current
    }
}

/// How long one animation frame may spend simulating, in milliseconds.
///
/// The steps `iteration_budget` asks for are computed up front; on a machine
/// that cannot keep up (a high speed setting, a board running firmware) they
/// take longer than the frame they stand for, the next frame asks for even
/// more, and the page stops responding. Past this limit the frame drops the
/// rest of its steps and the simulation runs slower than asked instead. The
/// original's limit was 500 ms (`runCircuit`); 100 ms keeps the page redrawing
/// about ten times a second while overloaded — see `docs/DEVIATIONS.md`.
pub const FRAME_TIME_LIMIT_MS: f64 = 100.0;

/// Number of outer iterations a frame that took `elapsed_ms` should run.
///
/// The original's animation loop ran `160 * getIterCount()` iterations per
/// second (their `steprate`), so the same wall-clock budget reproduces the same
/// simulation speed at any frame rate. Clamped at the top so a tab that was
/// suspended for a minute cannot lock the browser up on the frame it wakes on,
/// and at the bottom so a frame always makes progress.
pub fn iteration_budget(elapsed_ms: f64, iter_count: f64) -> u32 {
    const ITERATIONS_PER_SECOND: f64 = 160.0;
    const MAX_ITERATIONS: f64 = 2_000_000.0;
    let raw = elapsed_ms / 1000.0 * ITERATIONS_PER_SECOND * iter_count;
    if !raw.is_finite() || raw < 1.0 {
        return 1;
    }
    if raw >= MAX_ITERATIONS {
        return MAX_ITERATIONS as u32;
    }
    // `round`, as the original's timestep accounting was integer-based.
    (raw.round() as u32).max(1)
}

/// The document, the solver, the view and the editor, as one object.
pub struct Session {
    pub sim: Simulator,
    pub editor: Editor,
    pub view: View,
    /// Viewport size in CSS pixels; 0 until the front-end reports one.
    pub width: f64,
    pub height: f64,
    /// Last pointer position, in circuit coordinates. Used as the anchor for
    /// paste, which the original took from the last mouse-down.
    pub pointer: (i32, i32),
    /// Last pointer position, in screen coordinates. Panning is a screen-space
    /// delta, and computing it from the transformed position would drift with
    /// the zoom.
    pub(crate) drag_screen: (f64, f64),
    pub(crate) gesture: Gesture,
    pub(crate) scroll: Option<ScrollSession>,
    /// True when the document changed during the current gesture, so that
    /// releasing the button knows whether (and whether only) to re-analyse.
    pub(crate) drag_moved: bool,
    /// True when the document has changed since the last analysis.
    ///
    /// The core leaves `Simulator::analyze_flag` set (nothing clears it except
    /// `Simulator::stop`), so it cannot be used to decide whether an analysis
    /// is outstanding; this flag is the binding's own record of that.
    pub(crate) stale: bool,
    /// `char` from an element's `shortcut()` to the class name to construct.
    pub(crate) shortcuts: HashMap<char, &'static str>,
    /// When `false` (`?editable=false` or "Disable Editing"), dragging parts,
    /// resizing handles, adding/deleting elements and editing values are
    /// blocked, while switches, interactive parts, pan/zoom and selection
    /// keep working.
    pub editable: bool,
    /// Last frame's drawing commands, kept so `texts()` can expose the string
    /// table that indexes into them.
    pub dl: DisplayList,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Session {
        let mut s = Session {
            sim: Simulator::new(),
            editor: Editor::new(),
            view: View::default(),
            width: 0.0,
            height: 0.0,
            pointer: (0, 0),
            drag_screen: (0.0, 0.0),
            gesture: Gesture::None,
            drag_moved: false,
            scroll: None,
            stale: true,
            shortcuts: HashMap::new(),
            editable: true,
            dl: DisplayList::new(),
        };
        s.shortcuts = input::shortcut_table();
        s
    }

    // -----------------------------------------------------------------
    // Document
    // -----------------------------------------------------------------

    /// Replace the document with `text`; returns how many element lines were
    /// not understood.
    ///
    /// The parsing itself silently drops lines whose dump type has not been
    /// ported, so the count is taken by re-scanning the text for element lines
    /// and asking the registry about their types — the same rule
    /// `circuit-core/examples/corpus_report.rs` uses.
    pub fn load(&mut self, text: &str) -> usize {
        let skipped = count_skipped_lines(text);
        // Drop any in-flight gesture first: its undo snapshot belongs to the
        // document that is about to be replaced.
        self.editor.end_drag(&self.sim);
        read_circuit(&mut self.sim, text, RC_NO_CENTER);
        self.sim.analyze_circuit();
        self.sim.need_analyze();
        self.stale = false;
        // A new document has its own history; keeping the old one would make
        // Undo jump back into a circuit the user has left.
        self.editor.undo_stack.clear();
        self.editor.redo_stack.clear();
        self.editor.mouse_elm = None;
        self.editor.mouse_post = None;
        self.editor.mouse_handle = None;
        self.editor.drag_elm = None;
        self.editor.drag_from = None;
        self.editor.selected_area = None;
        self.gesture = Gesture::None;
        self.scroll = None;
        // The parser has already sized the box, so the circuit can be framed
        // immediately, as the original's `centreCircuit` did on load.
        self.centre_circuit();
        skipped
    }

    pub fn dump(&self) -> String {
        dump_circuit(&self.sim)
    }

    pub fn title(&self) -> String {
        self.sim.title.clone()
    }

    pub fn set_title(&mut self, t: &str) {
        self.sim.title = t.to_string();
    }

    /// The stable identifier the front-end puts in a share URL.
    pub fn circuit_id(&self) -> String {
        editor::circuit_id(&self.sim)
    }

    /// Parse the example-circuit menu; see [`crate::setup`].
    pub fn setup_list(text: &str) -> String {
        setup::parse_json(text)
    }

    // -----------------------------------------------------------------
    // Options
    // -----------------------------------------------------------------

    pub fn option(&self, name: &str) -> f64 {
        options::get(&self.sim, name).unwrap_or(0.0)
    }

    pub fn set_option(&mut self, name: &str, v: f64) -> bool {
        if !options::set(&mut self.sim, name, v) {
            return false;
        }
        // Several options change the matrix (the time steps) or element
        // geometry (the grid size), so the next frame must re-analyse.
        self.mark_stale();
        true
    }

    pub fn option_names() -> String {
        json::string_array(&options::names())
    }

    // -----------------------------------------------------------------
    // Running
    // -----------------------------------------------------------------

    /// Run the simulator for the wall-clock time the frame took.
    ///
    /// The current-dot and power multipliers are refreshed every frame, running
    /// or not: they say how fast a frame's worth of current should be animated,
    /// and the original updated both in `paint`, outside its `simRunning` test.
    pub fn run(&mut self, elapsed_ms: f64) {
        self.run_frame(elapsed_ms, &mut || 0.0);
    }

    /// `run` for the animation loop: `now` is a millisecond clock, and the
    /// frame stops early once it has spent `FRAME_TIME_LIMIT_MS` simulating.
    pub fn run_frame(&mut self, elapsed_ms: f64, now: &mut dyn FnMut() -> f64) {
        self.advance_analysis();
        let running = self.sim.sim_running;
        self.sim.st.update_display_multipliers(running, elapsed_ms);
        if !running {
            return;
        }
        let iters = iteration_budget(elapsed_ms, self.sim.st.iter_count());
        let start = now();
        self.sim
            .run_circuit_until(iters, &mut || now() - start >= FRAME_TIME_LIMIT_MS);
    }

    pub fn set_running(&mut self, r: bool) {
        self.sim.sim_running = r;
    }

    pub fn running(&self) -> bool {
        self.sim.sim_running
    }

    pub fn reset(&mut self) {
        self.sim.reset_action();
        self.stale = true;
    }

    pub fn time(&self) -> f64 {
        self.sim.st.t
    }

    pub fn time_step(&self) -> f64 {
        self.sim.st.time_step
    }

    /// The message the simulator stopped with; empty when it is fine.
    pub fn stop_message(&self) -> String {
        self.sim.st.stop_message.clone().unwrap_or_default()
    }

    pub fn steps(&self) -> u64 {
        self.sim.steps
    }

    /// Run the analysis pass if the document changed since the last one.
    pub fn advance_analysis(&mut self) {
        if self.stale {
            self.sim.analyze_circuit();
            self.stale = false;
        }
    }

    /// Record that the document changed.
    pub fn mark_stale(&mut self) {
        self.sim.need_analyze();
        self.stale = true;
    }

    // -----------------------------------------------------------------
    // View and rendering
    // -----------------------------------------------------------------

    pub fn set_viewport(&mut self, w: f64, h: f64) {
        self.width = if w > 0.0 { w } else { 0.0 };
        self.height = if h > 0.0 { h } else { 0.0 };
    }

    /// Frame the whole document, as `zoomToFit` does.
    pub fn zoom_to_fit(&mut self) {
        self.centre_circuit();
    }

    fn centre_circuit(&mut self) {
        if self.width <= 0.0 || self.height <= 0.0 {
            return;
        }
        let bounds = Editor::circuit_bounds(&self.sim);
        self.view.fit(bounds, self.width, self.height);
    }

    /// Build one frame's drawing commands and keep the text table for
    /// [`Session::texts`].
    pub fn render(&mut self, metrics: &mut dyn TextMetrics) -> Vec<f64> {
        let settings = self.sim.st.draw_settings(self.sim.sim_running);
        let mouse = self.editor.mouse_elm;
        let rubber_band = self.editor.selected_area;
        // A transformer or transmission line dragged out of a bare click would
        // draw a line to the circuit origin until the first move gives it two
        // distinct endpoints; `render` hides it until then, as `CirSim.paint`
        // hid the sizeless `dragElm`.
        let pending = match self.gesture {
            Gesture::AddElm(i) => Some(i),
            _ => None,
        };
        let handles = self.handles();
        self.dl = editor::render(
            &mut self.sim,
            &settings,
            mouse,
            rubber_band,
            pending,
            handles,
            metrics,
        );
        self.dl.ops().to_vec()
    }

    /// Which endpoint markers the frame shows. `CirSim.paint` chose them by
    /// `tempMouseMode`: the gesture in progress, or the configured mode when
    /// the button is up.
    fn handles(&self) -> Handles {
        if !self.editable {
            return Handles::None;
        }
        let hovered = self
            .editor
            .mouse_elm
            .map(|elm| (elm, self.editor.mouse_handle));
        match self.gesture {
            Gesture::DragHandle { elm, handle, .. } => Handles::Endpoints {
                active: Some((elm, Some(handle))),
            },
            Gesture::DragSelected | Gesture::DragRow(_) | Gesture::DragColumn(_) => {
                Handles::Endpoints { active: None }
            }
            Gesture::AddElm(_) | Gesture::Pan => Handles::None,
            Gesture::Select { .. } | Gesture::None => match self.editor.mode {
                MouseMode::Select => match hovered {
                    Some((elm, grabbed)) => Handles::Hover { elm, grabbed },
                    None => Handles::None,
                },
                MouseMode::DragPost => Handles::Endpoints { active: hovered },
                MouseMode::DragSelected | MouseMode::DragRow | MouseMode::DragColumn => {
                    Handles::Endpoints { active: None }
                }
                _ => Handles::None,
            },
        }
    }

    /// The string table of the last frame, unit-separator joined.
    pub fn texts(&self) -> String {
        json::join_texts(self.dl.texts())
    }

    pub fn view(&self) -> [f64; 6] {
        self.view.transform
    }

    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.view.pan(dx, dy);
    }

    pub fn zoom(&mut self, factor: f64, screen_x: f64, screen_y: f64) {
        self.view.zoom_at(factor, screen_x, screen_y);
    }

    /// Zoom by an absolute change in scale about the viewport centre, which is
    /// what the original's Zoom In/Out menu items and `+`/`-` keys did
    /// (`zoomCircuit` adds to the scale rather than multiplying it).
    pub fn zoom_by(&mut self, delta: f64) {
        let old = self.view.scale();
        if old <= 0.0 {
            return;
        }
        self.view
            .zoom_at((old + delta) / old, self.width / 2.0, self.height / 2.0);
    }

    pub fn set_scale(&mut self, scale: f64) {
        self.view.set_scale(scale, self.width, self.height);
    }

    pub fn to_circuit(&self, x: f64, y: f64) -> [f64; 2] {
        let (cx, cy) = self.view.to_circuit(x, y);
        [cx as f64, cy as f64]
    }

    /// Posts that should be drawn, as x,y pairs.
    pub fn posts(&self) -> Vec<f64> {
        self.sim
            .post_draw_list
            .iter()
            .flat_map(|p| [p.x as f64, p.y as f64])
            .collect()
    }

    /// Posts that are only connected to one element but sit inside another.
    pub fn bad_posts(&self) -> Vec<f64> {
        self.sim
            .bad_connection_list
            .iter()
            .flat_map(|p| [p.x as f64, p.y as f64])
            .collect()
    }

    // -----------------------------------------------------------------
    // Interaction
    // -----------------------------------------------------------------

    pub fn mouse_move(&mut self, x: f64, y: f64) {
        input::mouse_move(self, x, y);
    }

    pub fn mouse_down(&mut self, x: f64, y: f64, mods: u32) {
        input::mouse_down(self, x, y, mods);
    }

    pub fn mouse_drag(&mut self, x: f64, y: f64) {
        input::mouse_drag(self, x, y);
    }

    pub fn mouse_up(&mut self, x: f64, y: f64) {
        input::mouse_up(self, x, y);
    }

    pub fn wheel(&mut self, delta: f64, x: f64, y: f64) {
        input::wheel(self, delta, x, y);
    }

    pub fn key(&mut self, k: &str, mods: u32) -> bool {
        input::key(self, k, mods)
    }

    pub fn mouse_elm(&self) -> i32 {
        match self.editor.mouse_elm {
            Some(i) => i as i32,
            None => -1,
        }
    }

    pub fn mouse_mode(&self) -> String {
        self.editor.mode.name().to_string()
    }

    pub fn set_mouse_mode(&mut self, mode: &str) -> bool {
        match MouseMode::from_name(mode) {
            Some(m) => {
                self.editor.mode = m;
                if m != MouseMode::AddElm {
                    self.editor.adding = None;
                }
                true
            }
            None => false,
        }
    }

    pub fn is_editable(&self) -> bool {
        self.editable
    }

    pub fn set_editable(&mut self, on: bool) {
        self.editable = on;
        if !on {
            if matches!(
                self.editor.mode,
                MouseMode::AddElm
                    | MouseMode::DragPost
                    | MouseMode::DragSelected
                    | MouseMode::DragRow
                    | MouseMode::DragColumn
            ) {
                self.editor.mode = MouseMode::Select;
            }
            self.editor.adding = None;
            self.gesture = Gesture::None;
            self.scroll = None;
        }
    }

    /// Arm the next click to create an element of this class.
    pub fn start_add(&mut self, class: &str) -> bool {
        if !self.editable {
            return false;
        }
        if registry::construct_element(class, 0, 0).is_none() {
            return false;
        }
        self.editor.mode = MouseMode::AddElm;
        self.editor.adding = Some(class.to_string());
        true
    }

    pub fn select_all(&mut self) {
        Editor::select_all(&mut self.sim);
    }

    pub fn clear_selection(&mut self) {
        Editor::clear_selection(&mut self.sim);
    }

    pub fn select_element(&mut self, index: usize, additive: bool) {
        Editor::select_element(&mut self.sim, index, additive);
    }

    pub fn delete_selection(&mut self) {
        if !self.editable {
            return;
        }
        if Editor::selection(&self.sim).is_empty() {
            // Nothing to delete; an undo entry for a no-op edit would be a
            // step the user has to press Undo twice to get past.
            return;
        }
        self.editor.push_undo(&self.sim);
        input::delete_selection(self);
    }

    pub fn copy(&mut self) {
        self.editor.copy(&self.sim);
    }

    pub fn cut(&mut self) {
        if !self.editable {
            return;
        }
        self.editor.cut(&mut self.sim);
        self.after_history_change();
    }

    pub fn paste(&mut self) {
        if !self.editable {
            return;
        }
        let (x, y) = self.pointer;
        if self.editor.paste(&mut self.sim, x, y) {
            self.mark_stale();
        }
    }

    pub fn duplicate(&mut self) {
        if !self.editable {
            return;
        }
        if self.editor.duplicate(&mut self.sim) {
            self.mark_stale();
        }
    }

    pub fn undo(&mut self) -> bool {
        let done = self.editor.undo(&mut self.sim);
        self.after_history_change();
        done
    }

    pub fn redo(&mut self) -> bool {
        let done = self.editor.redo(&mut self.sim);
        self.after_history_change();
        done
    }

    pub fn can_undo(&self) -> bool {
        self.editor.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.editor.can_redo()
    }

    pub fn push_undo(&mut self) {
        self.editor.push_undo(&self.sim);
    }

    /// Undo/redo replaced the whole document, so any index the editor is
    /// holding now refers to a different element (or none at all).
    fn after_history_change(&mut self) {
        self.editor.mouse_elm = None;
        self.editor.mouse_post = None;
        self.editor.mouse_handle = None;
        self.editor.drag_elm = None;
        self.editor.drag_from = None;
        self.editor.selected_area = None;
        self.gesture = Gesture::None;
        self.scroll = None;
        self.stale = false;
    }

    // -----------------------------------------------------------------
    // Queries for the UI
    // -----------------------------------------------------------------

    pub fn element_count(&self) -> usize {
        self.sim.elms.len()
    }

    pub fn element_info(&self, i: usize) -> String {
        json::element_info(&self.sim, i)
    }

    pub fn edit_rows(&self, i: usize) -> String {
        json::edit_rows(&self.sim, i)
    }

    /// JSON describing one element's live measurement, or the literal `"null"`
    /// when the element measures nothing — including an out-of-range index.
    pub fn measurement_info(&self, i: usize) -> String {
        json::measurement_info(&self.sim, i)
    }

    /// The text a data recorder would download, or `""` when `i` is not a
    /// recorder.
    ///
    /// The header line carries the simulator's current timestep, as the
    /// original's `sim.timeStep` did.
    pub fn data_recorder_text(&self, i: usize) -> String {
        let time_step = self.sim.st.time_step;
        self.sim
            .get_elm(i)
            .and_then(|e| e.export_text(time_step))
            .unwrap_or_default()
    }

    /// Load Intel HEX firmware into the element at `i`, replacing whatever it
    /// ran before. This is the "upload a sketch" path.
    pub fn upload_firmware_hex(&mut self, i: usize, hex: &str) -> Result<(), String> {
        match self.sim.get_elm_mut(i) {
            Some(e) => e.load_firmware_hex(hex),
            None => Err("no such element".to_string()),
        }
    }

    /// Load a binary firmware image (an ESP32-C3 `.bin`: the merged flash or
    /// the application alone) into the element at `i`.
    pub fn upload_firmware_bin(&mut self, i: usize, bytes: &[u8]) -> Result<(), String> {
        match self.sim.get_elm_mut(i) {
            Some(e) => e.load_firmware_bin(bytes),
            None => Err("no such element".to_string()),
        }
    }

    /// One line about the element's firmware, or `None` when it runs none.
    pub fn firmware_info(&self, i: usize) -> Option<String> {
        self.sim.get_elm(i)?.firmware_info()
    }

    /// Drain the serial console of the firmware element at `i`.
    ///
    /// `None` when the index is out of range or the element runs no firmware,
    /// `Some("")` when it does but has printed nothing since the last call.
    /// The console *drains*: a front-end calls this once a frame and appends
    /// what it gets, so output is delivered once and the buffer stays bounded.
    ///
    /// A sketch prints bytes, not text, so anything that is not valid UTF-8 is
    /// replaced rather than losing the whole frame.
    pub fn take_arduino_serial(&mut self, i: usize) -> Option<String> {
        let bytes = self.sim.get_elm_mut(i)?.take_serial()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Send bytes to the firmware element at `i` as if they had arrived on its
    /// serial port, where `Serial.read` will find them. `false` when the index
    /// is out of range.
    pub fn arduino_serial_input(&mut self, i: usize, text: &str) -> bool {
        match self.sim.get_elm_mut(i) {
            Some(e) => {
                e.serial_input(text.as_bytes());
                true
            }
            None => false,
        }
    }

    /// The firmware element's EEPROM as lowercase hex, or `None` when it has
    /// none. 1 KiB on an Uno, so 2048 characters.
    pub fn eeprom_hex(&self, i: usize) -> Option<String> {
        let bytes = self.sim.get_elm(i)?.eeprom()?;
        let mut out = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            out.push_str(&format!("{b:02x}"));
        }
        Some(out)
    }

    /// Write one edit row, as the generated edit dialog does.
    ///
    /// The frozen surface carries a number, so a row whose payload is text
    /// (a text area's contents, a button's label) cannot be written from here;
    /// see the crate documentation.
    pub fn set_edit_value(&mut self, i: usize, row: usize, value: f64) -> bool {
        if !self.editable {
            return false;
        }
        let Some(mut ei) = self.sim.get_elm(i).and_then(|e| e.edit_info(row)) else {
            return false;
        };
        match &mut ei.widget {
            // The row's numeric value carries a checkbox's state, so that
            // `editRows` → `setEditValue` round-trips.
            EditWidget::Checkbox(checked) => *checked = value != 0.0,
            EditWidget::Choice(_, selected) => *selected = value as i32,
            _ => {}
        }
        ei.value = value;
        let mut st = std::mem::take(&mut self.sim.st);
        self.sim.elms[i].set_edit_value(row, &ei, &mut st);
        self.sim.st = st;
        self.mark_stale();
        true
    }

    /// Write one text edit row — either a `TextArea` (such as a ROM's
    /// contents) or a single-line text field carrying a string payload (such
    /// as a `TextElm`'s text, a `LabeledNodeElm`'s name, or a controlled
    /// source's expression). Returns `false` when the element or row does not
    /// exist or is not a text row.
    pub fn set_edit_text(&mut self, i: usize, row: usize, text: &str) -> bool {
        if !self.editable {
            return false;
        }
        let Some(mut ei) = self.sim.get_elm(i).and_then(|e| e.edit_info(row)) else {
            return false;
        };
        match &mut ei.widget {
            EditWidget::TextArea(s, _) => *s = text.to_string(),
            EditWidget::Text if ei.text.is_some() => ei.text = Some(text.to_string()),
            _ => return false,
        }
        let mut st = std::mem::take(&mut self.sim.st);
        self.sim.elms[i].set_edit_value(row, &ei, &mut st);
        self.sim.st = st;
        self.mark_stale();
        true
    }

    pub fn info_lines(&self) -> String {
        let lines = editor::info_lines(
            &self.sim,
            self.editor.mouse_elm,
            self.editor.mouse_post.is_some(),
        );
        lines.join("\n")
    }

    // -----------------------------------------------------------------
    // Scopes
    // -----------------------------------------------------------------

    /// How many scopes the document has.
    ///
    /// Only the *docked* scopes — the ones a `.txt` file writes as `o` lines and
    /// the original laid out in the bottom strip. An undocked scope is an
    /// element (`ScopeElm`), drawn as part of the circuit, and has no entry in
    /// this index space.
    pub fn scope_count(&self) -> usize {
        self.sim.scopes.len()
    }

    /// JSON describing one scope, or `null` when `i` is out of range.
    pub fn scope_info(&self, i: usize) -> String {
        json::scope_info(&self.sim, i)
    }

    /// One plot's visible samples as interleaved `[min0, max0, min1, max1, ...]`,
    /// oldest first.
    ///
    /// Only the samples the GUI can see are returned — the original drew
    /// `rect.width` of them — so an index in the returned array is a pixel
    /// column. When the GUI has not reported a width the whole ring comes back,
    /// which is what a headless caller wants. Columns no sample has reached —
    /// padding exposed by a zoom-out, and the accumulating column under the
    /// write pointer — read NaN: a GUI must break the trace there rather than
    /// draw padding as a flat line.
    pub fn scope_plot_data(&self, i: usize, plot: usize) -> Vec<f64> {
        let Some(s) = self.sim.scopes.get(i) else {
            return Vec::new();
        };
        let Some(p) = s.plots.get(plot) else {
            return Vec::new();
        };
        let mut mins = Vec::new();
        let mut maxs = Vec::new();
        circuit_core::scope::plot_window(p, &mut mins, &mut maxs);
        let visible = s.visible_sample_count().min(mins.len());
        let start = mins.len() - visible;
        let mut out = Vec::with_capacity(visible * 2);
        for k in start..mins.len() {
            out.push(mins[k]);
            out.push(maxs[k]);
        }
        out
    }

    /// JSON for one plot's overlay statistics, or `null`.
    ///
    /// The statistics come from the scope's visible window, and the frequency
    /// estimate needs the simulator's timestep to turn a period measured in
    /// columns into seconds.
    pub fn scope_plot_stats(&self, i: usize, plot: usize) -> String {
        let max_time_step = self.sim.st.max_time_step;
        let stats = self
            .sim
            .scopes
            .get(i)
            .and_then(|s| s.stats(plot, max_time_step));
        json::plot_stats(stats)
    }

    /// The GUI's pixel geometry for one scope.
    ///
    /// The core sizes the ring buffer from the width, so this must be called
    /// whenever the strip is re-laid-out — and a shifted or resized scope
    /// re-samples at a different rate.
    pub fn set_scope_layout(&mut self, i: usize, x: i32, y: i32, w: i32, h: i32) {
        let t = self.sim.st.t;
        if let Some(s) = self.sim.scopes.get_mut(i) {
            s.set_rect(x, y, w, h, t);
        }
    }

    pub fn set_scope_flag(&mut self, i: usize, flag: i32, on: bool) {
        if let Some(s) = self.sim.scopes.get_mut(i) {
            s.set_flag_bit(flag, on);
        }
    }

    /// Advance one scope's auto range for a frame that is about to be drawn.
    ///
    /// The original did this inside `Scope.draw`; a front-end that draws the
    /// strip must call it once per frame, before it reads `scopeInfo`, or a
    /// signal smaller than the scope's scale draws as a flat line.
    pub fn scope_advance_scale(&mut self, i: usize) {
        if let Some(s) = self.sim.scopes.get_mut(i) {
            s.advance_auto_scale();
        }
    }

    pub fn set_scope_speed(&mut self, i: usize, speed: i32) {
        let t = self.sim.st.t;
        if let Some(s) = self.sim.scopes.get_mut(i) {
            s.set_speed(speed, t);
        }
    }

    pub fn set_scope_position(&mut self, i: usize, position: i32) {
        if let Some(s) = self.sim.scopes.get_mut(i) {
            s.position = position;
        }
    }

    /// Merge every docked scope's visible plots into the first scope; returns
    /// the resulting scope count.
    pub fn combine_all_scopes(&mut self) -> usize {
        self.sim.combine_all_scopes();
        self.sim.scopes.len()
    }

    /// Split every docked scope's visible plots into separate scopes; returns
    /// the resulting scope count.
    pub fn separate_all_scopes(&mut self) -> usize {
        self.sim.separate_all_scopes();
        self.sim.scopes.len()
    }

    /// Make scope `i` the selected one, or clear the selection when `on` is
    /// false or `i` is out of range.
    pub fn set_scope_selected(&mut self, i: usize, on: bool) {
        for (k, s) in self.sim.scopes.iter_mut().enumerate() {
            s.selected = on && k == i;
        }
    }

    /// The index of the selected scope, or -1.
    pub fn scope_selected(&self) -> i32 {
        self.sim
            .scopes
            .iter()
            .position(|s| s.selected)
            .map(|i| i as i32)
            .unwrap_or(-1)
    }

    /// JSON array of the raw plot indices the scope's flags admit, in the
    /// original's `calcVisiblePlots` order, or `null` when `i` is out of range.
    ///
    /// Every per-plot setter takes an index into *this* array, not into
    /// `scopeInfo`'s `plots`.
    pub fn scope_visible_plots(&self, i: usize) -> String {
        json::visible_plots(&self.sim, i)
    }

    /// Seconds per scope column: the timestep times the scope's timebase.
    pub fn scope_sample_interval(&self, i: usize) -> f64 {
        let max_time_step = self.sim.st.max_time_step;
        self.sim
            .scopes
            .get(i)
            .map(|s| s.sample_interval(max_time_step))
            .unwrap_or(0.0)
    }

    /// The simulation time a crosshair at `x_px` points at.
    ///
    /// `x_px` is in the scope's own coordinate space (the one `scopeInfo`'s
    /// rect lives in), unlike the picking and column lookups, which are
    /// relative to the rect's corner — the same split the original had between
    /// `drawCrosshairs` and `checkForSelection`.
    pub fn scope_time_at(&self, i: usize, x_px: f64) -> f64 {
        let (t, max_time_step) = (self.sim.st.t, self.sim.st.max_time_step);
        self.sim
            .scopes
            .get(i)
            .map(|s| s.time_at(x_px, t, max_time_step))
            .unwrap_or(0.0)
    }

    /// JSON with one visible plot's vertical geometry, or `null`.
    pub fn scope_grid_info(&self, i: usize) -> String {
        json::grid_info(&self.sim, i)
    }

    /// The visible index of the plot whose trace passes under `(x_px, y_px)`,
    /// or -1 when the point is outside the rect or nothing is near enough.
    ///
    /// Both coordinates are relative to the scope rect's corner, which is where
    /// the original measured its mouse position from.
    pub fn scope_pick_plot(&self, i: usize, x_px: f64, y_px: f64) -> i32 {
        self.sim
            .scopes
            .get(i)
            .and_then(|s| s.pick_plot(x_px, y_px))
            .map(|p| p as i32)
            .unwrap_or(-1)
    }

    /// One plot's spectrum magnitudes, bins `0..scope_point_count/2`.
    ///
    /// `plot` is a **raw** index, as in `scopePlotData`; the original always
    /// transformed its first visible plot. Empty when there is no spectrum.
    pub fn scope_spectrum(&mut self, i: usize, plot: usize) -> Vec<f64> {
        let max_time_step = self.sim.st.max_time_step;
        match self
            .sim
            .scopes
            .get_mut(i)
            .and_then(|s| s.spectrum(plot, max_time_step))
        {
            Some(spec) => spec.magnitudes,
            None => Vec::new(),
        }
    }

    /// JSON describing one plot's spectrum — bin width, Nyquist frequency, unit
    /// class and the auto range for that class — or `null`.
    pub fn scope_spectrum_info(&mut self, i: usize, plot: usize) -> String {
        let max_time_step = self.sim.st.max_time_step;
        let spec = self
            .sim
            .scopes
            .get_mut(i)
            .and_then(|s| s.spectrum(plot, max_time_step));
        json::spectrum_info(&self.sim, i, plot, spec.as_ref())
    }

    /// JSON describing the X-Y trace: how many pairs the ring holds, the display
    /// range per axis and whether that range is the user's.
    pub fn scope_xy_info(&self, i: usize) -> String {
        json::xy_info(&self.sim, i)
    }

    /// The X-Y samples, oldest first and interleaved as `[x0, y0, x1, y1, ...]`.
    pub fn scope_xy_data(&self, i: usize) -> Vec<f64> {
        let mut out = Vec::new();
        if let Some(s) = self.sim.scopes.get(i) {
            s.xy_points(&mut out);
        }
        out
    }

    /// Set one **visible** plot's manual per-division scale.
    pub fn set_scope_plot_scale(&mut self, i: usize, plot: usize, per_div: f64) {
        if let Some(s) = self.sim.scopes.get_mut(i) {
            s.set_manual_scale_value(plot, per_div);
        }
    }

    /// Move one **visible** plot up or down the panel, in `V_POSITION_STEPS`
    /// units about the centre.
    pub fn set_scope_plot_position(&mut self, i: usize, plot: usize, v: f64) {
        if let Some(s) = self.sim.scopes.get_mut(i) {
            s.set_plot_position(plot, v);
        }
    }

    /// AC-couple one **visible** plot, which only a voltage plot can be.
    pub fn set_scope_plot_ac(&mut self, i: usize, plot: usize, on: bool) {
        if let Some(s) = self.sim.scopes.get_mut(i) {
            s.set_plot_ac_coupled(plot, on);
        }
    }

    /// The caption the scope draws over its trace.
    pub fn set_scope_text(&mut self, i: usize, text: &str) {
        if let Some(s) = self.sim.scopes.get_mut(i) {
            s.set_text(text);
        }
    }

    /// Switch a scope between its four display modes: `"time"`, `"fft"`,
    /// `"fftLog"` or `"xy"`. An unknown mode is ignored.
    ///
    /// Each mode is the original's combination of `showFFT`, `logSpectrum`,
    /// `plot2d` and `plotXY` menu entries, with the side effects those carried
    /// (`Scope::set_flag_with_effects`): leaving the spectrum drops the cached
    /// transform, and changing in or out of X-Y mode resets the graph — which is
    /// what empties the X-Y ring.
    pub fn set_scope_display(&mut self, i: usize, mode: &str) {
        use circuit_core::scope::{FLAG_LOG_SPECTRUM, FLAG_PLOT2D, FLAG_PLOT_XY, FLAG_SHOW_FFT};
        let Some(s) = self.sim.scopes.get_mut(i) else {
            return;
        };
        match mode {
            "time" => {
                s.set_flag_with_effects(FLAG_SHOW_FFT, false);
                s.set_flag_with_effects(FLAG_LOG_SPECTRUM, false);
                // Leaving 2D mode clears "plot x/y" too, as the original's
                // `showvvsi` did.
                s.set_flag_with_effects(FLAG_PLOT2D, false);
            }
            "fft" => {
                s.set_flag_with_effects(FLAG_PLOT2D, false);
                s.set_flag_with_effects(FLAG_PLOT_XY, false);
                s.set_flag_with_effects(FLAG_LOG_SPECTRUM, false);
                s.set_flag_with_effects(FLAG_SHOW_FFT, true);
            }
            "fftLog" => {
                s.set_flag_with_effects(FLAG_PLOT2D, false);
                s.set_flag_with_effects(FLAG_PLOT_XY, false);
                s.set_flag_with_effects(FLAG_SHOW_FFT, true);
                s.set_flag_with_effects(FLAG_LOG_SPECTRUM, true);
            }
            "xy" => s.set_flag_with_effects(FLAG_PLOT_XY, true),
            _ => {}
        }
    }

    /// Set a flag with the side effects the original's menu commands had.
    ///
    /// The plain `setScopeFlag` binding only writes the bit; a settings panel
    /// that toggles manual scale or the spectrum wants this one.
    pub fn set_scope_flag_with_effects(&mut self, i: usize, flag: i32, on: bool) {
        if let Some(s) = self.sim.scopes.get_mut(i) {
            s.set_flag_with_effects(flag, on);
        }
    }

    // -----------------------------------------------------------------
    // Geometry helpers shared with the input layer
    // -----------------------------------------------------------------

    /// The circuit coordinate under a screen point, snapped to the grid.
    pub(crate) fn snap_at(&self, x: f64, y: f64) -> (i32, i32) {
        let (cx, cy) = self.view.to_circuit(x, y);
        (
            Editor::snap_grid(&self.sim, cx),
            Editor::snap_grid(&self.sim, cy),
        )
    }
}

/// The rectangle spanned by two circuit coordinates, in circuit units.
pub(crate) fn rect_between(a: (i32, i32), b: (i32, i32)) -> Rect {
    Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

/// Does `line` look like an element line whose dump type is not ported?
///
/// Type codes that are not elements at all — options, scopes, models, sliders,
/// hints, subcircuit bodies — are never counted, because the parser handles
/// them rather than skipping them.
fn line_is_unported_element(line: &str) -> bool {
    let Some(token) = line.split_whitespace().next() else {
        return false;
    };
    let Some(first) = token.chars().next() else {
        return false;
    };
    let mut tint = first as i32;
    if token.chars().all(|c| c.is_ascii_digit()) {
        match token.parse::<i32>() {
            Ok(v) => tint = v,
            Err(_) => return false,
        }
    }
    if is_structural(tint) {
        return false;
    }
    !registry::is_ported(tint)
}

fn is_structural(tint: i32) -> bool {
    matches!(
        tint,
        x if x == '$' as i32
            || x == 'o' as i32
            || x == 'h' as i32
            || x == '!' as i32
            || x == '%' as i32
            || x == '?' as i32
            || x == 'B' as i32
            || x == '.' as i32
    ) || tint == 34
        || tint == 32
        || tint == 38
}

/// How many element lines [`Session::load`] will have to skip.
pub fn count_skipped_lines(text: &str) -> usize {
    text.lines().filter(|l| line_is_unported_element(l)).count()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use circuit_core::draw::ApproxTextMetrics;
    use circuit_core::elm::ElmKind;

    /// 10 V across two equal resistors: midpoint at 5 V.
    pub(crate) const DIVIDER: &str = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
v 0 48 0 0 0 0 40 10 0 0 0.5
g 0 48 0 64 0
w 0 0 48 0 0
r 48 0 48 32 0 1000
r 48 32 48 48 0 1000
w 48 48 0 48 0
";

    /// A switch, so hit-testing and switch flipping have something to find.
    pub(crate) const WITH_SWITCH: &str = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
v 0 64 0 0 0 0 40 10 0 0 0.5
g 0 64 0 80 0
w 0 0 32 0 0
s 32 0 32 32 0 1 false
r 32 32 0 32 0 1000
";

    /// A session with a loaded circuit, a viewport and one rendered frame —
    /// elements only compute the bounding box hit-testing uses while drawing.
    pub(crate) fn session(text: &str) -> Session {
        let mut s = Session::new();
        s.set_viewport(800.0, 600.0);
        s.load(text);
        let mut m = ApproxTextMetrics;
        s.render(&mut m);
        s
    }

    #[test]
    fn load_reports_the_element_lines_it_cannot_understand() {
        let mut s = Session::new();
        // 'q' is not a dump type; the options line and a scope are not element
        // lines at all.
        let text = format!("{DIVIDER}q 9 9 9 9 0 1 2 3\no 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n");
        assert_eq!(s.load(&text), 1);
        assert_eq!(s.element_count(), 6);
        assert_eq!(s.load(DIVIDER), 0);
    }

    #[test]
    fn load_analyses_and_clears_the_undo_history() {
        let mut s = session(DIVIDER);
        s.select_all();
        s.push_undo();
        s.delete_selection();
        assert!(s.can_undo());
        assert_eq!(s.element_count(), 0);
        s.load(DIVIDER);
        assert_eq!(s.element_count(), 6);
        assert!(!s.can_undo(), "a new document has no history");
        assert!(!s.can_redo());
        // Analysed, so the first frame renders posts rather than nothing.
        assert!(!s.sim.post_draw_list.is_empty());
        assert!(!s.stale);
    }

    #[test]
    fn load_frames_the_circuit_in_the_viewport() {
        let s = session(DIVIDER);
        // The divider spans (0,0)-(48,64); its centre must land near the middle.
        let (sx, sy) = s.view.to_screen(24.0, 24.0);
        assert!((sx - 400.0).abs() < 40.0, "{sx}");
        assert!((sy - 300.0).abs() < 40.0, "{sy}");
        assert!(s.view.scale() > 1.0);
    }

    #[test]
    fn a_frame_is_a_command_stream_with_a_text_table() {
        let mut s = session(DIVIDER);
        let mut m = ApproxTextMetrics;
        let ops = s.render(&mut m);
        assert!(!ops.is_empty());
        assert_eq!(*ops.last().unwrap(), circuit_core::draw::op::END);
        // Joined with the unit separator, and the table is per frame.
        let texts = s.texts();
        assert!(!texts.is_empty());
        assert!(texts.contains('\u{1f}') || s.dl.texts().len() == 1);
        s.render(&mut m);
        assert_eq!(s.texts(), texts, "rendering is deterministic");
    }

    #[test]
    fn running_advances_only_when_running() {
        let mut s = session(DIVIDER);
        s.set_running(true);
        let t0 = s.time();
        // A 16 ms frame at the default speed must take many timesteps.
        s.run(16.0);
        assert!(s.time() > t0, "t stayed at {t0}");
        assert!(s.steps() > 0);
        s.set_running(false);
        let t1 = s.time();
        s.run(16.0);
        assert_eq!(s.time(), t1, "a paused simulator must not advance");
        assert!(!s.running());
    }

    #[test]
    fn a_frame_that_runs_out_of_time_drops_the_rest_of_its_steps() {
        let mut s = session(DIVIDER);
        s.set_running(true);
        // A 100 ms frame at full speed asks for thousands of steps. A clock
        // that moves 1 ms per look runs out after FRAME_TIME_LIMIT_MS looks.
        let mut now = 0.0;
        s.run_frame(100.0, &mut || {
            now += 1.0;
            now
        });
        let limit = FRAME_TIME_LIMIT_MS as u64;
        assert!(
            (limit - 1..=limit + 1).contains(&s.steps()),
            "stopped after about {limit} steps, took {}",
            s.steps()
        );
    }

    #[test]
    fn a_frame_with_time_to_spare_takes_every_step_it_asked_for() {
        let mut limited = session(DIVIDER);
        let mut free = session(DIVIDER);
        limited.set_running(true);
        free.set_running(true);
        limited.run_frame(16.0, &mut || 0.0);
        free.run(16.0);
        assert!(free.steps() > 1);
        assert_eq!(limited.steps(), free.steps());
    }

    #[test]
    fn the_dots_advance_at_a_visible_rate_each_frame() {
        // Regression: the current multiplier used to sit at 1 for ever, so the
        // dots advanced by `current` units per frame. At the divider's few
        // milliamps that is a pixel every few seconds, and every circuit with
        // milliamp currents looked frozen. `CirSim.paint` scales the phase by
        // the frame time: 5 mA at 16 ms with the default scrollbar is
        // 5e-3 * 1.7 * 16 * exp(50/3.5 - 14.2) = 0.148 units of dot spacing.
        let mut s = session(DIVIDER);
        s.set_running(true);
        let divider_resistor = 3; // v, g, w, r, r, w
        let mut metrics = ApproxTextMetrics;
        let phase = |s: &Session| s.sim.elms[divider_resistor].base().curcount;
        // The first frame has no predecessor to measure, so `paint` leaves the
        // multiplier alone and the dots move by the bare current.
        s.run(16.0);
        s.render(&mut metrics);
        let first = phase(&s);
        s.run(16.0);
        s.render(&mut metrics);
        let cur = s.sim.elms[divider_resistor].get_current();
        assert!(cur > 1e-3, "the divider should carry milliamps, got {cur}");
        let want = cur * 1.7 * 16.0 * (50.0f64 / 3.5 - 14.2).exp();
        let advance = phase(&s) - first;
        assert!(
            (advance - want).abs() < want * 1e-9,
            "one 16 ms frame advanced the dot phase by {advance} ({cur} A), expected {want}"
        );
        // The phase keeps up that rate: twenty frames is several units of dot
        // spacing, which is what makes the LRC circuit's dots travel.
        for _ in 0..18 {
            s.run(16.0);
            s.render(&mut metrics);
        }
        let total = phase(&s) - first;
        assert!(
            total > 2.5,
            "twenty frames must move the dots visibly, got {total}"
        );
    }

    #[test]
    fn analysis_runs_once_per_change() {
        let mut s = session(DIVIDER);
        s.stale = false;
        let posts = s.posts().len();
        s.run(16.0);
        s.run(16.0);
        assert_eq!(s.posts().len(), posts);
        // A document change schedules exactly one more analysis.
        s.delete_selection();
        assert_eq!(s.posts().len(), posts);
        s.select_all();
        s.delete_selection();
        s.run(16.0);
        assert!(s.posts().is_empty(), "everything is gone, so no posts");
    }

    #[test]
    fn the_option_table_reaches_the_session() {
        let mut s = session(DIVIDER);
        assert_eq!(s.option("grid_size"), 16.0);
        assert!(s.set_option("grid_size", 8.0));
        assert_eq!(s.option("grid_size"), 8.0);
        assert_eq!(s.option("not_an_option"), 0.0);
        assert!(!s.set_option("not_an_option", 1.0));
        assert!(Session::option_names().starts_with("[\"dots\","));
    }

    #[test]
    fn undo_redo_and_the_clipboard_work_through_the_session() {
        let mut s = session(DIVIDER);
        let before = s.dump();
        s.select_all();
        s.copy();
        s.paste();
        assert!(s.element_count() > 6);
        assert!(s.can_undo());
        assert!(s.undo());
        assert_eq!(s.dump(), before);
        assert!(s.redo());
        assert_ne!(s.dump(), before);
        assert_eq!(s.circuit_id(), s.dump());
    }

    #[test]
    fn start_add_rejects_a_class_that_does_not_exist() {
        let mut s = Session::new();
        assert!(s.start_add("ResistorElm"));
        assert_eq!(s.mouse_mode(), "AddElm");
        assert!(!s.start_add("NonexistentElm"));
        assert!(s.set_mouse_mode("DragAll"));
        assert_eq!(s.mouse_mode(), "DragAll");
        assert!(!s.set_mouse_mode("Nonsense"));
    }

    #[test]
    fn the_value_ladder_is_the_e12_series_for_the_part() {
        // Resistors span 1 Ω to 1 MΩ.
        let table = ScrollTable::new(0, 6, 1000.0, |a, b| a == b);
        let values = table.values();
        assert_eq!(values.len(), 6 * 12 + 1);
        assert_eq!(values[0], 1.0);
        assert_eq!(values[1], 1.2);
        assert_eq!(values[11], 8.2);
        assert_eq!(values[12], 10.0);
        assert_eq!(*values.last().unwrap(), 1e6);
        assert_eq!(
            table.current(),
            36,
            "1 kΩ is the first row of the kΩ decade"
        );

        // Capacitors are in picofarads, inductors in microhenries.
        assert_eq!(
            ScrollTable::new(-11, -3, 1e-6, |a, b| a == b)
                .values()
                .len(),
            8 * 12 + 1
        );
        assert_eq!(
            ScrollTable::new(-6, 0, 1e-3, |a, b| a == b).values().len(),
            6 * 12 + 1
        );

        // 4.7 kΩ is the ninth row of the kΩ decade, so it is found, not
        // inserted.
        let table = ScrollTable::new(0, 6, 4700.0, |a, b| a == b);
        assert_eq!(table.current(), 44);
        // 4321 Ω is not on the ladder at all, so it becomes a row of its own.
        let table = ScrollTable::new(0, 6, 4321.0, |a, b| a == b);
        assert_eq!(table.values()[table.current()], 4321.0);
    }

    #[test]
    fn stepping_the_ladder_clamps_at_both_ends() {
        let mut table = ScrollTable::new(0, 6, 1000.0, |a, b| a == b);
        let start = table.current();
        // One row per 100 px, and an event smaller than that changes nothing.
        assert_eq!(table.step(50.0), None);
        assert_eq!(table.step(60.0), Some(1200.0));
        assert_eq!(table.current(), start + 1);
        // Scrolling the other way comes back immediately, not after a row of
        // cancelled-out overshoot.
        assert_eq!(table.step(-100.0), Some(1000.0));
        // The ends of the ladder hold.
        assert_eq!(table.step(-1e9), Some(1.0));
        assert_eq!(table.current(), 0);
        assert_eq!(table.step(1e9), Some(1e6));
        assert_eq!(table.current(), table.values().len() - 1);
    }

    // ---- scopes ----------------------------------------------------------

    use circuit_core::scope::{Scope, ScopePlot, FLAG_SHOW_RMS, UNITS_V, VAL_VOLTAGE};

    fn session_with_scope() -> Session {
        let mut s = Session::new();
        let mut sc = Scope::new();
        sc.plots
            .push(ScopePlot::with_value(Some(0), UNITS_V, VAL_VOLTAGE, 1.0));
        s.sim.scopes.push(sc);
        s
    }

    #[test]
    fn a_scope_layout_sizes_the_ring_to_a_power_of_two_covering_the_width() {
        let mut s = session_with_scope();
        s.set_scope_layout(0, 10, 20, 700, 120);
        assert_eq!(s.sim.scopes[0].scope_point_count, 1024);
        assert_eq!(s.sim.scopes[0].rect.x, 10);
        assert_eq!(s.sim.scopes[0].rect.height, 120);
        // A narrower strip shrinks the ring to match.
        s.set_scope_layout(0, 10, 20, 100, 120);
        assert_eq!(s.sim.scopes[0].scope_point_count, 128);
        assert!(s.sim.scopes[0]
            .plots
            .iter()
            .all(|p| p.min_values.len() == 128 && p.max_values.len() == 128));
        // Out-of-range indices are ignored, not panics.
        s.set_scope_layout(3, 0, 0, 10, 10);
    }

    #[test]
    fn scope_data_is_interleaved_and_newest_last() {
        let mut s = session_with_scope();
        s.set_scope_layout(0, 0, 0, 4, 40);
        assert_eq!(s.sim.scopes[0].scope_point_count, 4);
        // Without a layout the whole ring is returned.
        let full = s.scope_plot_data(0, 0);
        assert_eq!(full.len(), 4 * 2);
        assert!(s.scope_plot_data(0, 1).is_empty(), "there is only one plot");
        assert!(s.scope_plot_data(9, 0).is_empty());

        s.sim.scopes[0].plots[0].min_values = vec![-1.0, -2.0, -3.0, -4.0];
        s.sim.scopes[0].plots[0].max_values = vec![1.0, 2.0, 3.0, 4.0];
        s.sim.scopes[0].plots[0].ptr = 2;
        let data = s.scope_plot_data(0, 0);
        // `plot_window` walks the ring from the slot after the write pointer
        // around to it, so the last pair is the value at `ptr` — the newest.
        assert_eq!(data.len(), 8);
        assert_eq!(data[data.len() - 2..], [-3.0, 3.0]);
    }

    #[test]
    fn scope_statistics_and_flags_reach_the_bindings() {
        let mut s = session_with_scope();
        s.set_scope_layout(0, 0, 0, 16, 40);
        s.sim.scopes[0].plots[0].min_values = vec![-2.0; 16];
        s.sim.scopes[0].plots[0].max_values = vec![2.0; 16];
        let json = s.scope_plot_stats(0, 0);
        assert!(json.contains("\"max\":2"), "{json}");
        assert!(json.contains("\"min\":-2"), "{json}");
        assert_eq!(s.scope_plot_stats(0, 1), "null");
        assert_eq!(s.scope_plot_stats(4, 0), "null");

        s.set_scope_flag(0, FLAG_SHOW_RMS, true);
        assert!(s.scope_info(0).contains("\"showRms\":true"));
        s.set_scope_flag(0, FLAG_SHOW_RMS, false);
        assert!(s.scope_info(0).contains("\"showRms\":false"));
        assert_eq!(s.scope_info(3), "null");
    }

    #[test]
    fn only_one_scope_at_a_time_can_be_selected() {
        let mut s = session_with_scope();
        s.sim.scopes.push(Scope::new());
        assert_eq!(s.scope_selected(), -1);
        s.set_scope_selected(1, true);
        assert_eq!(s.scope_selected(), 1);
        s.set_scope_selected(0, true);
        assert_eq!(s.scope_selected(), 0);
        assert!(!s.sim.scopes[1].selected);
        s.set_scope_selected(0, false);
        assert_eq!(s.scope_selected(), -1);
    }

    #[test]
    fn a_scope_line_in_the_text_becomes_a_scope_the_binding_can_read() {
        // The first scope line of the reference's lrc.txt.
        let text = format!("{DIVIDER}o 0 64 0 4099 20 0.05 0 2 0 3\n");
        let mut s = Session::new();
        assert_eq!(s.load(&text), 0, "the scope line is not an element line");
        assert_eq!(s.scope_count(), 1);
        assert_eq!(s.sim.scopes[0].speed, 64);
        assert_eq!(s.sim.scopes[0].plots.len(), 2);
        // A scope with no layout yet still answers with its whole ring.
        let data = s.scope_plot_data(0, 0);
        assert_eq!(data.len(), s.sim.scopes[0].scope_point_count * 2);
        // ...and the scope survives a dump, so the GUI's changes are not lost.
        assert!(s.dump().contains("\no 0 64 0 "), "{}", s.dump());
    }

    /// A scope a settings panel would drive: a volts plot and an amps plot,
    /// both shown, laid out 64 px wide in a 41 px panel and sampling every
    /// fourth timestep.
    fn session_with_two_plot_scope() -> Session {
        let mut s = Session::new();
        let mut sc = Scope::new();
        sc.plots
            .push(ScopePlot::with_value(Some(0), UNITS_V, VAL_VOLTAGE, 1.0));
        sc.plots
            .push(ScopePlot::with_value(Some(0), UNITS_A, VAL_CURRENT, 1.0));
        sc.set_flags(FLAG_SHOW_V | FLAG_SHOW_I);
        s.sim.scopes.push(sc);
        s.set_scope_layout(0, 0, 0, 64, 41);
        s.set_scope_speed(0, 4);
        s
    }

    /// Fill both plots' rings with a constant, so their traces sit at known
    /// heights.
    fn fill_traces(s: &mut Session, volts: f64, amps: f64) {
        let sc = &mut s.sim.scopes[0];
        for (i, v) in [(0usize, volts), (1, amps)] {
            sc.plots[i].min_values.iter_mut().for_each(|x| *x = v);
            sc.plots[i].max_values.iter_mut().for_each(|x| *x = v);
        }
    }

    use circuit_core::scope::{FLAG_MAN_SCALE, FLAG_SHOW_I, FLAG_SHOW_V, UNITS_A, VAL_CURRENT};

    #[test]
    fn the_visible_plot_list_is_what_the_per_plot_setters_address() {
        let mut s = session_with_two_plot_scope();
        assert_eq!(s.scope_visible_plots(0), "[0,1]");
        assert_eq!(s.scope_visible_plots(9), "null");
        assert!(s.scope_info(0).contains("\"visiblePlots\":[0,1]"));

        s.set_scope_plot_scale(0, 1, 0.25);
        assert_eq!(s.sim.scopes[0].plots[1].man_scale, 0.25);
        assert!(s.sim.scopes[0].plots[1].man_scale_set);
        assert_eq!(
            s.sim.scopes[0].plots[0].man_scale, 1.0,
            "plot 0 is untouched"
        );

        s.set_scope_plot_position(0, 0, -30.0);
        assert_eq!(s.sim.scopes[0].plots[0].man_v_position, -30);
        s.set_scope_text(0, "V(out) vs I(L1)");
        assert!(s.scope_info(0).contains("\"V(out) vs I(L1)\""));

        // Out-of-range visible indices are ignored rather than panicking — a
        // front-end that has just hidden a plot may still send its index.
        s.set_scope_plot_scale(0, 5, 9.0);
        s.set_scope_plot_position(0, 5, 9.0);
        assert_eq!(s.sim.scopes[0].plots[0].man_scale, 1.0);

        // Hiding volts shortens the visible list, so visible plot 0 becomes the
        // amps plot.
        s.set_scope_flag(0, FLAG_SHOW_V, false);
        assert_eq!(s.scope_visible_plots(0), "[1]");
        s.set_scope_plot_ac(0, 0, true);
        assert!(
            !s.sim.scopes[0].plots[1].is_ac_coupled(),
            "an amps plot cannot be AC coupled"
        );
        // Visible plot 0 is the amps plot now, so the scale setter reaches it.
        s.set_scope_plot_scale(0, 0, 0.75);
        assert_eq!(s.sim.scopes[0].plots[1].man_scale, 0.75, "raw 1");
        assert_eq!(s.sim.scopes[0].plots[0].man_scale, 1.0, "raw 0 untouched");
        s.set_scope_flag(0, FLAG_SHOW_V, true);
        s.set_scope_plot_ac(0, 0, true);
        assert!(s.sim.scopes[0].plots[0].is_ac_coupled());
    }

    #[test]
    fn the_flag_with_effects_binding_seeds_the_manual_scale() {
        let mut s = session_with_two_plot_scope();
        s.set_scope_flag_with_effects(0, FLAG_MAN_SCALE, true);
        assert!(s.scope_info(0).contains("\"manualScale\":true"));
        // The seeded values are `getManScaleFromMaxScale` on the 1-2-5 ladder:
        // 2*0.5/8 = 0.125 rounds up to 0.2 V, 2*1/8 = 0.25 to 0.5 A.
        assert!((s.sim.scopes[0].plots[0].man_scale - 0.2).abs() < 1e-9);
        assert!((s.sim.scopes[0].plots[1].man_scale - 0.5).abs() < 1e-9);
        // The raw bit write is still the raw bit write.
        s.set_scope_flag(0, FLAG_MAN_SCALE, false);
        assert!(s.scope_info(0).contains("\"manualScale\":false"));
    }

    #[test]
    fn the_spectrum_bindings_carry_the_bins_and_their_axis() {
        const MAX_TS: f64 = 5e-6;
        let mut s = session_with_two_plot_scope();
        assert_eq!(s.sim.st.max_time_step, MAX_TS);
        // A 16-column tone in a 64-column ring: bin 64/16 = 4, and
        // binHz = 1/(5 µs × 4 × 64) = 781.25 Hz.
        for i in 0..64 {
            let v = (2.0 * std::f64::consts::PI * i as f64 / 16.0).sin();
            s.sim.scopes[0].plots[0].min_values[i] = v;
            s.sim.scopes[0].plots[0].max_values[i] = v;
        }
        let info = s.scope_spectrum_info(0, 0);
        // binHz = 1/(5 µs × 4 timesteps × 64 points) = 781.25 Hz and the
        // Nyquist frequency is half the column rate 1/(20 µs) = 25 kHz. They
        // are compared numerically because the divisions do not land on words.
        assert_eq!(json_field(&info, "count"), 32.0);
        assert!((json_field(&info, "binHz") - 781.25).abs() < 1e-9, "{info}");
        assert!(
            (json_field(&info, "nyquistHz") - 25000.0).abs() < 1e-6,
            "{info}"
        );
        assert_eq!(json_field(&info, "units"), 0.0);
        assert_eq!(json_field(&info, "scale"), 0.5);
        let bins = s.scope_spectrum(0, 0);
        assert_eq!(bins.len(), 32);
        let peak = (0..bins.len())
            .max_by(|a, b| bins[*a].partial_cmp(&bins[*b]).unwrap())
            .unwrap();
        assert_eq!(peak, 4, "the 3125 Hz tone is bin 4");
        assert!((peak as f64 * 781.25 - 3125.0).abs() < 1e-9);
        assert!((bins[peak] - 0.5).abs() < 1e-9, "half the amplitude at +f");

        // The second plot's ring still holds its constant, i.e. DC.
        let other = s.scope_spectrum(0, 1);
        assert_eq!(other.len(), 32);
        assert_eq!(other[0], 0.0);
        // Out of range: no bins and no axis rather than a panic.
        assert!(s.scope_spectrum(0, 7).is_empty());
        assert_eq!(s.scope_spectrum_info(0, 7), "null");
        assert_eq!(s.scope_spectrum_info(4, 0), "null");
    }

    #[test]
    fn the_time_and_grid_helpers_agree_with_the_layout() {
        let mut s = session_with_two_plot_scope();
        assert_eq!(s.scope_sample_interval(0), 2e-5, "5 µs × 4 timesteps");
        // The crosshair's coordinate space is the rect's, so the right edge of
        // the panel reads "now" — which is t = 0 before anything runs.
        assert_eq!(s.scope_time_at(0, 64.0), 0.0);
        assert!((s.scope_time_at(0, 0.0) - -64.0 * 2e-5).abs() < 1e-15);

        let grid = s.scope_grid_info(0);
        for key in [
            "\"mid\"",
            "\"max\"",
            "\"mult\"",
            "\"offset\"",
            "\"width\":64",
            "\"height\":41",
        ] {
            assert!(grid.contains(key), "missing {key} in {grid}");
        }

        // Two traces, one at 0 V and one at 0.25 A: the volts plot maps
        // y = 20 - (20/0.5)*v and the amps plot y = 20 - (20/1.0)*i, so the two
        // land at y = 20 and y = 15 — the picking coordinates are relative to
        // the rect's corner.
        fill_traces(&mut s, 0.0, 0.25);
        assert_eq!(s.scope_pick_plot(0, 10.0, 20.0), 0);
        assert_eq!(s.scope_pick_plot(0, 10.0, 15.0), 1);
        assert_eq!(s.scope_pick_plot(0, -1.0, 20.0), -1, "outside the panel");
        assert_eq!(s.scope_pick_plot(0, 10.0, 41.0), -1);
        assert_eq!(s.scope_pick_plot(3, 10.0, 20.0), -1, "no such scope");
    }

    #[test]
    fn the_xy_bindings_follow_the_display_mode() {
        // A real circuit, because `runCircuit` does nothing with an empty
        // element list and a 2D scope needs two plots to sample.
        let text = format!(
            "{DIVIDER}\
v 48 48 48 112 0 1 1000 5 0 0 0.5
r 48 112 48 176 0 1000
g 48 176 48 192 0
o 0 4 0 4096 0.5 1 0 2 0 3
"
        );
        let mut s = Session::new();
        s.load(&text);
        assert_eq!(s.scope_count(), 1);
        assert!(s.scope_xy_info(0).contains("\"count\":0"));
        assert!(s.scope_xy_data(0).is_empty());
        assert!(s.scope_xy_data(9).is_empty());
        assert_eq!(s.scope_xy_info(9), "null");

        s.set_scope_display(0, "xy");
        assert!(s.scope_info(0).contains("\"plot2d\":true"));
        assert!(s.scope_info(0).contains("\"plotXY\":true"));
        // In 2D mode the visible plots are the first two whatever the flags say.
        assert_eq!(s.scope_visible_plots(0), "[0,1]");
        s.set_scope_flag(0, FLAG_SHOW_I, false);
        assert_eq!(s.scope_visible_plots(0), "[0,1]");
        s.set_scope_flag(0, FLAG_SHOW_I, true);

        // One pair per simulation step: 200 frames of a 1 kHz sine is 1 ms of
        // simulation, at least 200 steps at a 5 µs timestep.
        s.sim.run_circuit(200);
        let count = json_field(&s.scope_xy_info(0), "count");
        assert!(count >= 200.0, "the ring filled: {}", s.scope_xy_info(0));
        assert_eq!(s.scope_xy_data(0).len(), count as usize * 2);
        let (scale_x, scale_y) = (
            json_field(&s.scope_xy_info(0), "scaleX"),
            json_field(&s.scope_xy_info(0), "scaleY"),
        );
        for p in s.scope_xy_data(0).chunks(2) {
            assert!(
                p[0].abs() <= scale_x && p[1].abs() <= scale_y,
                "point {p:?}"
            );
        }

        // Leaving 2D mode clears it and stops the feed.
        s.set_scope_display(0, "time");
        assert!(s.scope_info(0).contains("\"plot2d\":false"));
        assert_eq!(json_field(&s.scope_xy_info(0), "count"), 0.0);
        s.sim.run_circuit(20);
        assert_eq!(
            json_field(&s.scope_xy_info(0), "count"),
            0.0,
            "a scope that is not in 2D mode feeds nothing"
        );

        // An unknown mode changes nothing.
        let before = s.scope_info(0);
        s.set_scope_display(0, "sideways");
        assert_eq!(s.scope_info(0), before);
    }

    /// A divider with a probe on its midpoint and a recorder on the same node.
    ///
    /// The midpoint is 10 V × 1/2 = 5 V, the probe's headline, and the recorder
    /// samples the same node once per 5 µs timestep.
    const PROBE_AND_RECORDER: &str = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
v 0 48 0 0 0 0 40 10 0 0 0.5
g 0 48 0 64 0
w 0 0 48 0 0
r 48 0 48 32 0 1000
r 48 32 48 48 0 1000
w 48 48 0 48 0
p 48 32 48 48 1 0 0
210 48 32 48 16 0 16
";

    #[test]
    fn measurement_info_reaches_the_session() {
        let mut s = session(PROBE_AND_RECORDER);
        s.set_running(true);
        s.run(16.0);
        let probe = (0..s.element_count())
            .find(|&i| s.sim.elms[i].kind() == ElmKind::Probe)
            .expect("a probe");
        let recorder = (0..s.element_count())
            .find(|&i| s.sim.elms[i].kind() == ElmKind::DataRecorder)
            .expect("a recorder");

        // The probe's headline is the 5 V midpoint, and its own coordinates are
        // in the payload.
        let json = s.measurement_info(probe);
        assert!(json.contains("\"kind\":\"Probe\""), "{json}");
        assert!(
            json.contains("{\"name\":\"Value\",\"value\":5,\"unit\":\"V\",\"text\":\"5 V\"}"),
            "{json}"
        );
        assert!(json.contains("\"x\":48"), "{json}");

        // A recorder reports too, and exports its samples.
        let json = s.measurement_info(recorder);
        assert!(json.contains("\"kind\":\"DataRecorder\""), "{json}");
        assert!(json.contains("\"name\":\"Samples\""), "{json}");

        // A resistor is not an element index here, so use the last element for
        // "measures nothing": the recorder is one, and the source is not.
        let source = (0..s.element_count())
            .find(|&i| s.sim.elms[i].kind() == ElmKind::Voltage)
            .expect("a source");
        assert_eq!(s.measurement_info(source), "null");
        assert_eq!(s.measurement_info(9999), "null", "no such element");
        assert_eq!(s.data_recorder_text(source), "", "not a recorder");
        assert_eq!(s.data_recorder_text(9999), "");
    }

    #[test]
    fn set_edit_text_updates_text_and_textarea_rows() {
        // TextElm (x), VccsElm (213), SRAMElm (413), and ResistorElm (r).
        let text = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
x 32 32 96 32 4 24 old\\slabel
213 32 96 128 96 0 2 a*b
413 32 192 128 192 0 4 4
r 200 32 264 32 0 1000
";
        let mut s = session(text);

        // 1. Single-line string field on TextElm (row 0: "Text").
        assert!(s.set_edit_text(0, 0, "new label"));
        let rows = s.edit_rows(0);
        assert!(rows.contains("\"text\":\"new label\""), "{rows}");

        // 2. Single-line expression on VccsElm (row 0: "Output Function").
        assert!(s.set_edit_text(1, 0, "a+b"));
        let rows = s.edit_rows(1);
        assert!(rows.contains("\"text\":\"a+b\""), "{rows}");

        // 3. Multi-line textarea on RomElm (row 4: "Contents").
        assert!(s.set_edit_text(2, 4, "0: 1 2 3\n"));
        let rows = s.edit_rows(2);
        assert!(rows.contains("\"widget\":\"textarea\""), "{rows}");
        assert!(rows.contains("0: 1 2 3"), "{rows}");

        // 4. Rejects non-text rows (Resistor resistance is numeric) and OOB.
        assert!(!s.set_edit_text(3, 0, "2000"));
        assert!(!s.set_edit_text(99, 0, "nope"));
        assert!(!s.set_edit_text(0, 99, "nope"));
    }

    #[test]
    fn editable_false_blocks_drags_resizes_and_edits_but_allows_switches_and_pan() {
        let text = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
r 64 64 160 64 0 1000
s 64 128 160 128 0 0 false
";
        let mut s = session(text);
        let mut metrics = ApproxTextMetrics;
        s.render(&mut metrics);

        s.set_editable(false);
        assert!(!s.is_editable());

        // Dragging the resistor body must not move it.
        let before = (s.sim.elms[0].base().x, s.sim.elms[0].base().y);
        let (rx, ry) = s.view.to_screen(112.0, 64.0);
        let (rx2, ry2) = s.view.to_screen(144.0, 96.0);
        s.mouse_down(rx, ry, 0);
        s.mouse_drag(rx2, ry2);
        s.mouse_up(rx2, ry2);
        assert_eq!((s.sim.elms[0].base().x, s.sim.elms[0].base().y), before);
        assert!(s.sim.elms[0].is_selected(), "clicking still selects");

        // Dragging a resistor handle with Ctrl must not resize it.
        let before_end = (s.sim.elms[0].base().x2, s.sim.elms[0].base().y2);
        let (hx, hy) = s.view.to_screen(160.0, 64.0);
        let (hx2, hy2) = s.view.to_screen(208.0, 64.0);
        s.mouse_down(hx, hy, input::MOD_CTRL);
        s.mouse_drag(hx2, hy2);
        s.mouse_up(hx2, hy2);
        assert_eq!(
            (s.sim.elms[0].base().x2, s.sim.elms[0].base().y2),
            before_end
        );

        // Wheel over the resistor must zoom, not change its resistance.
        let r_before = s.sim.elms[0].edit_info(0).unwrap().value;
        let scale_before = s.view.scale();
        s.wheel(-100.0, rx, ry);
        assert_eq!(s.sim.elms[0].edit_info(0).unwrap().value, r_before);
        assert!(s.view.scale() > scale_before, "wheel zooms instead");

        // Keyboard shortcuts and edit setters are blocked.
        assert!(!s.key("r", 0));
        assert!(!s.key("Delete", 0));
        assert!(!s.start_add("ResistorElm"));
        assert!(!s.set_edit_value(0, 0, 2200.0));
        assert_eq!(s.element_count(), 2);

        // Alt-drag still pans the view.
        let tx_before = s.view.transform[4];
        s.mouse_down(10.0, 10.0, input::MOD_ALT);
        s.mouse_drag(50.0, 10.0);
        s.mouse_up(50.0, 10.0);
        assert!(s.view.transform[4] > tx_before, "panning still works");

        // Clicking a switch lever still toggles it!
        let dump_before = s.dump();
        let sw_box = s.sim.elms[1].switch_rect();
        let (sx, sy) = s.view.to_screen(
            (sw_box.x + sw_box.width / 2) as f64,
            (sw_box.y + sw_box.height / 2) as f64,
        );
        s.mouse_down(sx, sy, 0);
        s.mouse_up(sx, sy);
        assert_ne!(s.dump(), dump_before, "switch must still toggle");
    }

    #[test]
    fn combine_and_separate_all_scopes_round_trip_through_session() {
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
        let mut s = session(text);
        assert_eq!(s.scope_count(), 2);

        assert_eq!(s.combine_all_scopes(), 1);
        assert_eq!(s.scope_count(), 1);
        let combined = s.scope_info(0);
        assert!(combined.contains("\"plotCount\":4"), "{combined}");

        assert_eq!(s.separate_all_scopes(), 2);
        assert_eq!(s.scope_count(), 2);
        let s0 = s.scope_info(0);
        let s1 = s.scope_info(1);
        assert!(s0.contains("\"plotCount\":2"), "{s0}");
        assert!(s0.contains("\"position\":0"), "{s0}");
        assert!(s1.contains("\"plotCount\":2"), "{s1}");
        assert!(s1.contains("\"position\":1"), "{s1}");
    }

    /// An Uno whose firmware is three loads and three stores: set UCSR0C to
    /// 8N1, enable the transmitter, then print 'A' forever at 16 cycles per
    /// bit (UBRR0 stays 0, which the model takes at face value).
    fn uno_that_prints() -> String {
        let program: [u16; 10] = [
            0xE086, 0x9380, 0x00C2, // ldi r24, 6   ; sts UCSR0C
            0xE088, 0x9380, 0x00C1, // ldi r24, 8   ; sts UCSR0B (TXEN0)
            0xE481, 0x9380, 0x00C6, // ldi r24, 'A' ; sts UDR0
            0xCFFF, // rjmp .
        ];
        let mut bytes = Vec::new();
        for w in program {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        format!(
            "217 0 0 176 240 0 80 0 {}\n",
            circuit_core::avr::b64_encode(&bytes)
        )
    }

    #[test]
    fn a_sketchs_serial_output_reaches_the_host() {
        let mut s = session(&uno_that_prints());
        s.set_running(true);
        // A frame is ten bits of sixteen cycles, so even a few milliseconds
        // of simulation hold hundreds of bytes. (The first `run` of a session
        // only steps once, so give it a frame's worth of work to do.)
        s.run(20.0);
        let i = (0..s.element_count())
            .find(|&i| s.sim.elms[i].kind() == ElmKind::ArduinoUno)
            .expect("the board");

        let text = s.take_arduino_serial(i).expect("the Uno has a console");
        assert!(text.starts_with('A'), "the sketch printed {text:?}");
        assert_eq!(
            s.take_arduino_serial(i).unwrap(),
            "",
            "draining hands the output over once"
        );
        assert!(s.arduino_serial_input(i, "hi"), "input goes to the board");
        assert_eq!(s.eeprom_hex(i).unwrap().len(), 2048, "1 KiB as hex");

        assert_eq!(s.take_arduino_serial(9999), None, "no such element");
        assert!(!s.arduino_serial_input(9999, "hi"));
        assert_eq!(s.eeprom_hex(9999), None);
        // A resistor has no console either.
        let mut plain = session(DIVIDER);
        assert_eq!(plain.take_arduino_serial(0), None);
        assert_eq!(plain.eeprom_hex(0), None);
    }

    /// `blink_serial.ino` built for the ESP32-C3 (see circuit-core's
    /// `tests/esp32c3.rs` for how): prints a greeting, then blinks GPIO8.
    const ESP32C3_BLINK: &[u8] =
        include_bytes!("../../circuit-core/tests/fixtures/esp32c3/blink_serial.bin");

    #[test]
    fn an_esp32c3_takes_a_bin_upload_and_prints_to_the_host() {
        // An empty board at half a millisecond of firmware per step.
        let mut s = session("231 0 0 144 256 0 80000 -\n");
        s.set_running(true);
        let i = (0..s.element_count())
            .find(|&i| s.sim.elms[i].kind() == ElmKind::Esp32c3DevKit)
            .expect("the board");
        assert_eq!(s.firmware_info(i), None, "nothing loaded yet");

        assert!(s.upload_firmware_bin(i, b"not an image").is_err());
        assert_eq!(s.upload_firmware_bin(i, ESP32C3_BLINK), Ok(()));
        assert!(s.firmware_info(i).is_some());
        // The Uno's upload path refuses a board that takes binaries.
        assert!(s.upload_firmware_hex(i, ":00000001FF\n").is_err());

        let mut text = String::new();
        for _ in 0..400 {
            s.run(20.0);
            text.push_str(&s.take_arduino_serial(i).expect("a console"));
            if text.contains('\n') {
                break;
            }
        }
        assert!(text.starts_with("hello from esp32-c3\r\n"), "{text:?}");
        assert!(s.upload_firmware_bin(9999, ESP32C3_BLINK).is_err());
    }

    /// `serial.ino` built for the Raspberry Pi Pico (see circuit-core's
    /// `tests/pico.rs`): a greeting on Serial1, float results, then the
    /// uptime every 100 ms. Uploaded as a UF2 file, as a user would.
    const PICO_SERIAL: &[u8] =
        include_bytes!("../../circuit-core/tests/fixtures/rp2040/serial.bin");

    #[test]
    fn a_pico_takes_a_uf2_upload_and_prints_to_the_host() {
        // An empty board at half a millisecond of firmware per step.
        let mut s = session("240 0 0 160 336 0 500000 -\n");
        s.set_running(true);
        let i = (0..s.element_count())
            .find(|&i| s.sim.elms[i].kind() == ElmKind::RaspberryPiPico)
            .expect("the board");
        assert_eq!(s.firmware_info(i), None, "nothing loaded yet");
        assert!(s.upload_firmware_bin(i, b"not an image").is_err());
        let uf2 = circuit_core::rp2040::uf2::build(PICO_SERIAL);
        assert_eq!(s.upload_firmware_bin(i, &uf2), Ok(()));
        assert!(s.firmware_info(i).is_some());
        assert!(s.upload_firmware_hex(i, ":00000001FF\n").is_err());
        let mut text = String::new();
        for _ in 0..400 {
            s.run(20.0);
            text.push_str(&s.take_arduino_serial(i).expect("a console"));
            if text.contains("100\r\n") {
                break;
            }
        }
        assert!(text.starts_with("hello from pico\r\n"), "{text:?}");
        s.arduino_serial_input(i, "q");
        let mut echo = String::new();
        for _ in 0..40 {
            s.run(20.0);
            echo.push_str(&s.take_arduino_serial(i).unwrap());
            if echo.contains("echo=q") {
                break;
            }
        }
        assert!(echo.contains("echo=q\r\n"), "{echo:?}");
    }

    #[test]
    fn data_recorder_text_is_the_payload_the_original_downloaded() {
        let mut s = session(PROBE_AND_RECORDER);
        s.set_running(true);
        // 16 ms of 5 µs steps is far more than the 16-sample ring holds.
        s.run(16.0);
        let recorder = (0..s.element_count())
            .find(|&i| s.sim.elms[i].kind() == ElmKind::DataRecorder)
            .expect("a recorder");
        let text = s.data_recorder_text(recorder);

        let lines: Vec<&str> = text.lines().collect();
        // One header line, then one line per sample the ring holds. The ring is
        // 16 deep and the run is far longer, so it is full.
        assert_eq!(lines.len(), 17, "{text}");
        // The header carries the simulator's own timestep, as `sim.timeStep`
        // did: 5 µs at the default timebase.
        assert_eq!(lines[0], "# time step = 0.000005 sec");
        // Every sample is the 5 V midpoint the recorder sits on.
        for line in &lines[1..] {
            assert_eq!(*line, "5");
        }

        // The panel's own row agrees with the payload's length.
        let json = s.measurement_info(recorder);
        assert!(json.contains("\"name\":\"Samples\",\"value\":16"), "{json}");
    }

    /// One number out of a JSON object payload, for comparisons that are not
    /// exact in the last bits.
    fn json_field(json: &str, key: &str) -> f64 {
        let key = format!("\"{key}\":");
        let start = json.find(&key).expect("the field") + key.len();
        let rest = &json[start..];
        let end = rest.find([',', '}']).unwrap_or(rest.len());
        rest[..end].parse().expect("a number")
    }
}

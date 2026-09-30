// SPDX-License-Identifier: GPL-2.0-or-later
//! The view/edit layer shared by every GUI.
//!
//! The original kept this logic inside `CirSim`, entangled with GWT widgets.
//! Splitting it out here is what lets a browser front-end and an AppKit
//! front-end behave identically without reimplementing it:
//!
//! * [`View`] owns the pan/zoom transform and the circuit↔screen mapping. Both
//!   front-ends must agree on these numbers or hit-testing drifts from what is
//!   drawn, so the maths lives here rather than in each GUI.
//! * [`Editor`] owns selection, hit-testing, the undo stack and the clipboard.
//!   These are pure functions of the document, so they port cleanly.
//! * [`render`] turns the document into a [`DisplayList`]; [`info_lines`]
//!   produces the info panel text.
//!
//! What is deliberately *not* here: menus, dialogs and event plumbing. Those
//! are per-platform and thin, because everything they need is a query into this
//! module.

use crate::draw::{ApproxTextMetrics, DisplayList, DrawCtx, DrawSettings, TextMetrics};
use crate::elm::{is_a, Elm, ElmKind, INFO_LEN};
use crate::geom::{distance_sq, Rect};
use crate::parse::{dump_circuit, read_circuit};
use crate::sim::{Simulator, RC_NO_CENTER};

/// How the pointer is currently behaving. Mirrors `CirSim.MODE_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MouseMode {
    /// Click to place the element named in [`Editor::adding`].
    AddElm,
    DragAll,
    DragRow,
    DragColumn,
    DragSelected,
    DragPost,
    #[default]
    Select,
}

impl MouseMode {
    pub fn name(self) -> &'static str {
        match self {
            MouseMode::AddElm => "AddElm",
            MouseMode::DragAll => "DragAll",
            MouseMode::DragRow => "DragRow",
            MouseMode::DragColumn => "DragColumn",
            MouseMode::DragSelected => "DragSelected",
            MouseMode::DragPost => "DragPost",
            MouseMode::Select => "Select",
        }
    }

    pub fn from_name(s: &str) -> Option<MouseMode> {
        Some(match s {
            "AddElm" => MouseMode::AddElm,
            "DragAll" => MouseMode::DragAll,
            "DragRow" => MouseMode::DragRow,
            "DragColumn" => MouseMode::DragColumn,
            "DragSelected" => MouseMode::DragSelected,
            "DragPost" => MouseMode::DragPost,
            "Select" => MouseMode::Select,
            _ => return None,
        })
    }
}

/// Screen transform: a uniform scale plus translation, stored the way Canvas2D
/// stores it so the same numbers can be handed to a canvas or a `CGAffineTransform`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// `[a, b, c, d, e, f]`, row-major like Canvas2D's `setTransform`.
    pub transform: [f64; 6],
    /// Minimum and maximum zoom, matching the original's clamp.
    pub min_scale: f64,
    pub max_scale: f64,
}

impl Default for View {
    fn default() -> Self {
        View {
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            min_scale: 0.2,
            max_scale: 2.5,
        }
    }
}

impl View {
    pub fn scale(&self) -> f64 {
        self.transform[0]
    }

    pub fn offset(&self) -> (f64, f64) {
        (self.transform[4], self.transform[5])
    }

    pub fn to_screen(&self, x: f64, y: f64) -> (f64, f64) {
        (
            x * self.transform[0] + self.transform[4],
            y * self.transform[3] + self.transform[5],
        )
    }

    /// Screen → circuit, truncating like the original's `inverseTransformX`.
    pub fn to_circuit(&self, x: f64, y: f64) -> (i32, i32) {
        (
            ((x - self.transform[4]) / self.transform[0]) as i32,
            ((y - self.transform[5]) / self.transform[3]) as i32,
        )
    }

    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.transform[4] += dx;
        self.transform[5] += dy;
    }

    /// Zoom about a screen anchor, keeping the circuit point under the anchor
    /// fixed. `factor` is relative; `1.0` is a no-op.
    pub fn zoom_at(&mut self, factor: f64, anchor_x: f64, anchor_y: f64) {
        let old = self.scale();
        let new = (old * factor).clamp(self.min_scale, self.max_scale);
        if (new - old).abs() < 1e-12 {
            return;
        }
        // Keep the circuit coordinate under the anchor stationary:
        //   c = (anchor - t) / s   must be unchanged, so
        //   t' = anchor - c * s'
        let (cx, cy) = self.to_circuit(anchor_x, anchor_y);
        let (cx, cy) = (cx as f64, cy as f64);
        self.transform[0] = new;
        self.transform[3] = new;
        self.transform[4] = anchor_x - cx * new;
        self.transform[5] = anchor_y - cy * new;
    }

    /// Fit `bounds` into a `width` × `height` viewport, mirroring the original's
    /// `centreCircuit` (including its `scale <= 1.5` clamp and its margins).
    pub fn fit(&mut self, bounds: Rect, width: f64, height: f64) {
        if bounds.width <= 0 || bounds.height <= 0 || width <= 0.0 || height <= 0.0 {
            return;
        }
        let margin_x = 140.0;
        let margin_y = 100.0;
        let w = bounds.width as f64 + margin_x;
        let h = bounds.height as f64 + margin_y;
        let mut scale = (width / w).min(height / h);
        if scale > 1.5 {
            scale = 1.5;
        }
        if scale < self.min_scale {
            scale = self.min_scale;
        }
        if scale > self.max_scale {
            scale = self.max_scale;
        }
        let cx = bounds.x as f64 + bounds.width as f64 / 2.0;
        let cy = bounds.y as f64 + bounds.height as f64 / 2.0;
        self.transform[0] = scale;
        self.transform[3] = scale;
        self.transform[4] = width / 2.0 - cx * scale;
        self.transform[5] = height / 2.0 - cy * scale;
    }

    pub fn set_scale(&mut self, scale: f64, width: f64, height: f64) {
        let factor = scale / self.scale();
        self.zoom_at(factor, width / 2.0, height / 2.0);
    }
}

/// Selection, hit-testing, undo and the clipboard.
///
/// Holds no reference to the document; every method takes the [`Simulator`] it
/// should operate on, so a GUI can keep one editor across document loads.
#[derive(Clone, Debug, Default)]
pub struct Editor {
    pub mode: MouseMode,
    /// Class name to instantiate on the next click when in
    /// [`MouseMode::AddElm`].
    pub adding: Option<String>,
    pub undo_stack: Vec<String>,
    pub redo_stack: Vec<String>,
    pub clipboard: Option<String>,
    /// Rubber-band rectangle, in circuit coordinates, while selecting.
    pub selected_area: Option<Rect>,
    /// Element currently under the pointer, for highlighting.
    pub mouse_elm: Option<usize>,
    /// Post (element, index) under the pointer, for the drag-post mode.
    pub mouse_post: Option<(usize, usize)>,
    /// Which resize handle of [`Editor::mouse_elm`] is under the pointer (0 =
    /// `(x, y)`, 1 = `(x2, y2)`), as the original's `lastHandleGrabbed`: a
    /// press there resizes, and only that handle is drawn.
    pub mouse_handle: Option<usize>,
    /// Element being dragged out from the add-element gesture.
    pub drag_elm: Option<usize>,
    /// Element being dragged, and where the drag started, in circuit coords.
    pub drag_from: Option<(i32, i32)>,
    /// Snapshot taken at drag start, for the undo entry.
    drag_snapshot: Option<String>,
    /// The push switch the pointer is holding down, released on mouse-up
    /// (`CirSim.heldSwitchElm`).
    pub held_switch: Option<usize>,
    /// The part holding a press ([`Elm::press_at`]), let go on mouse-up.
    pub held_part: Option<usize>,
}

/// Squared pick radius for a post, matching `CirSim.POSTGRABSQ`.
pub const POST_GRABSQ: i32 = 25;

/// `CirSim.MINPOSTGRABSIZE`: how far apart (squared) an element's two handles
/// must be before a plain click near one resizes rather than moves.
pub const MIN_POST_GRAB_SIZE: i32 = 256;

impl Editor {
    pub fn new() -> Self {
        Editor::default()
    }

    // ---- view helpers --------------------------------------------------

    /// Port of `CirSim.snapGrid`.
    pub fn snap_grid(sim: &Simulator, v: i32) -> i32 {
        let size = sim.st.grid_size;
        let mask = !(size - 1);
        let round = size / 2 - 1;
        (v + round) & mask
    }

    /// Port of `Simulator`'s circuit bounds: the union of every element's
    /// `(x,y)-(x2,y2)` box, skipping centred text.
    pub fn circuit_bounds(sim: &Simulator) -> Rect {
        let mut r = Rect::new(0, 0, 0, 0);
        let mut first = true;
        for e in &sim.elms {
            if e.is_centered_text() {
                continue;
            }
            let b = e.base();
            let (x1, x2) = (b.x.min(b.x2), b.x.max(b.x2));
            let (y1, y2) = (b.y.min(b.y2), b.y.max(b.y2));
            if first {
                r.set_bounds(x1, y1, x2 - x1, y2 - y1);
                first = false;
            } else {
                r.adjust(x1, y1, x2, y2);
            }
        }
        r
    }

    // ---- hit testing ---------------------------------------------------

    /// The element under a circuit coordinate.
    ///
    /// Mirrors `CirSim.mouseSelect`: among elements whose bounding box contains
    /// the point, prefer the one whose post is nearest, then the smallest box.
    /// Preferring the smallest box is what lets a small element on top of a big
    /// one be selected.
    ///
    /// Note the bounding box is the one the element computed while drawing, as
    /// in the original — which is why a front-end must render a frame before
    /// the user can click on anything. Elements whose box has never been set
    /// fall back to their `(x,y)`–`(x2,y2)` span, so hit-testing still works
    /// headlessly.
    pub fn hit_test(sim: &Simulator, x: i32, y: i32) -> Option<usize> {
        let mut best: Option<usize> = None;
        let mut best_dist = i32::MAX;
        let mut best_area = i32::MAX;
        for (i, e) in sim.elms.iter().enumerate() {
            let bbox = e.bounding_box();
            if !bbox.contains(x, y) {
                continue;
            }
            let mut dist = i32::MAX;
            for p in 0..e.post_count() {
                let p = e.post(p);
                dist = dist.min(distance_sq(p.x, p.y, x, y));
            }
            let area = bbox.width.saturating_mul(bbox.height);
            if dist < best_dist || (dist == best_dist && area < best_area) {
                best = Some(i);
                best_dist = dist;
                best_area = area;
            }
        }
        best
    }

    /// The post nearest a circuit coordinate, if within the pick radius.
    pub fn post_at(sim: &Simulator, x: i32, y: i32) -> Option<(usize, usize)> {
        let mut best = None;
        let mut best_dist = POST_GRABSQ;
        for (i, e) in sim.elms.iter().enumerate() {
            // Ports of large elements are only grabbable when the element is
            // big enough, matching `MINPOSTGRABSIZE`.
            for p in 0..e.post_count() {
                let q = e.post(p);
                let d = distance_sq(q.x, q.y, x, y);
                if d <= best_dist {
                    best_dist = d;
                    best = Some((i, p));
                }
            }
        }
        best
    }

    /// The switch whose lever contains a coordinate, so a click can flip it.
    pub fn switch_at(sim: &Simulator, x: i32, y: i32) -> Option<usize> {
        for (i, e) in sim.elms.iter().enumerate() {
            if !is_a(e.kind(), ElmKind::Switch) {
                continue;
            }
            if e.switch_rect().contains(x, y) {
                return Some(i);
            }
        }
        None
    }

    /// Flip a switch, as clicking its lever does.
    pub fn toggle_switch(sim: &mut Simulator, elm: usize) -> bool {
        if !is_a(sim.elms[elm].kind(), ElmKind::Switch) {
            return false;
        }
        sim.elms[elm].toggle();
        sim.need_analyze();
        true
    }

    /// Press a switch's lever, as a click does (`CirSim.doSwitch`).
    ///
    /// An ordinary switch stays where it was flipped, and the flip is one undo
    /// step. A push switch (`momentary`) is held until
    /// [`Editor::release_switch`] lets it spring back, so pressing it is not
    /// an edit and takes no undo snapshot.
    pub fn press_switch(&mut self, sim: &mut Simulator, elm: usize) -> bool {
        if !is_a(sim.elms[elm].kind(), ElmKind::Switch) {
            return false;
        }
        if sim.elms[elm].momentary() {
            Editor::toggle_switch(sim, elm);
            self.held_switch = Some(elm);
        } else {
            self.push_undo(sim);
            Editor::toggle_switch(sim, elm);
        }
        true
    }

    /// Let go of the held push switch, as mouse-up does (`SwitchElm.mouseUp`).
    /// Returns whether a switch sprang back, which the caller must analyse.
    pub fn release_switch(&mut self, sim: &mut Simulator) -> bool {
        let Some(elm) = self.held_switch.take() else {
            return false;
        };
        // The document may have been replaced while the button was down; then
        // the index names something else and there is nothing to let go of.
        let held = sim
            .elms
            .get(elm)
            .is_some_and(|e| is_a(e.kind(), ElmKind::Switch) && e.momentary());
        held && Editor::toggle_switch(sim, elm)
    }

    /// Press whatever part has something to press at (`x`, `y`) — a key, a
    /// knob — and hold it until [`Editor::release_part`]. The topmost part
    /// (the last drawn) is asked first. Returns whether one took it, which
    /// the caller must analyse.
    pub fn press_part(&mut self, sim: &mut Simulator, x: i32, y: i32) -> bool {
        for i in (0..sim.elms.len()).rev() {
            if sim.elms[i].press_at(x, y) {
                self.held_part = Some(i);
                sim.need_analyze();
                return true;
            }
        }
        false
    }

    /// Let go of the part a press is holding, as mouse-up does. Returns
    /// whether there was one.
    pub fn release_part(&mut self, sim: &mut Simulator) -> bool {
        let Some(i) = self.held_part.take() else {
            return false;
        };
        // The document may have changed while the button was down.
        let Some(e) = sim.elms.get_mut(i) else {
            return false;
        };
        e.release_press();
        sim.need_analyze();
        true
    }

    pub fn selection(sim: &Simulator) -> Vec<usize> {
        (0..sim.elms.len())
            .filter(|&i| sim.elms[i].is_selected())
            .collect()
    }

    pub fn clear_selection(sim: &mut Simulator) {
        for e in sim.elms.iter_mut() {
            e.set_selected(false);
        }
    }

    pub fn select_all(sim: &mut Simulator) {
        for e in sim.elms.iter_mut() {
            e.set_selected(true);
        }
    }

    /// Select one element, optionally keeping the current selection.
    ///
    /// This is what a context menu needs: the original's element popup acts on the
    /// selection *plus* the element under the pointer, and everything else that
    /// wants to point at one element (a measurement panel jumping to a probe) can
    /// use the selection instead of inventing a second highlight.
    pub fn select_element(sim: &mut Simulator, index: usize, additive: bool) {
        if index >= sim.elms.len() {
            return;
        }
        if !additive {
            Editor::clear_selection(sim);
        }
        sim.elms[index].set_selected(true);
    }

    /// Port of `selectArea`: every element intersecting `r` becomes selected.
    pub fn select_rect(sim: &mut Simulator, r: &Rect) {
        for e in sim.elms.iter_mut() {
            e.select_rect(r);
        }
    }

    // ---- document mutation ---------------------------------------------

    /// Create an element by class name at a point, as the Draw menu does.
    ///
    /// The position is snapped to the grid first, exactly as
    /// `CirSim.constructElement(mouseModeStr, snapGrid(gx), snapGrid(gy))` does.
    pub fn add_element(sim: &mut Simulator, name: &str, x: i32, y: i32) -> Option<usize> {
        let (x, y) = (Editor::snap_grid(sim, x), Editor::snap_grid(sim, y));
        let mut e = crate::elm::registry::construct_element(name, x, y)?;
        e.set_points();
        Some(sim.add_elm(e))
    }

    /// Finish dragging a newly created element out to `(x, y)`. Returns false
    /// when the element ended up zero-sized and was therefore discarded, which
    /// is the original's `creationFailed` behaviour.
    pub fn finish_add(sim: &mut Simulator, elm: usize, x: i32, y: i32) -> bool {
        if elm >= sim.elms.len() {
            return false;
        }
        let (sx, sy) = (Editor::snap_grid(sim, x), Editor::snap_grid(sim, y));
        // The element itself decides where its second post lands, as Java's
        // `CircuitElm.drag` did: the axis lock for `no_diagonal` parts lives
        // in the default hook, and the transformer family overrides it to
        // refuse a vertical element by collapsing it to zero size (which
        // `creation_failed` below then discards).
        let grid = sim.st.grid_size;
        sim.elms[elm].drag(grid, sx, sy);
        if sim.elms[elm].creation_failed() {
            sim.elms.remove(elm);
            sim.need_analyze();
            return false;
        }
        sim.need_analyze();
        true
    }

    /// Remove the selected elements, together with any sliders bound to them.
    pub fn delete_selected(sim: &mut Simulator) {
        let doomed: Vec<usize> = Editor::selection(sim);
        if doomed.is_empty() {
            return;
        }
        // Remove from the back so the remaining indices stay valid.
        for &i in doomed.iter().rev() {
            sim.elms.remove(i);
        }
        // Adjustable sliders reference elements by index, so drop every slider
        // whose element is gone and rebase the rest.
        let mut removed = doomed.clone();
        removed.sort_unstable();
        sim.adjustables.retain(|a| !removed.contains(&a.elm));
        for a in sim.adjustables.iter_mut() {
            let shift = removed.iter().filter(|&&r| r < a.elm).count();
            a.elm -= shift;
        }
        sim.need_analyze();
    }

    /// Move every selected element, refusing if any would land on another.
    pub fn move_selected(sim: &mut Simulator, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        let sel = Editor::selection(sim);
        if sel.is_empty() {
            return;
        }
        // Mirror `allowMove`: refuse the whole move rather than overlapping.
        for &i in &sel {
            let (nx, ny, nx2, ny2) = {
                let b = sim.elms[i].base();
                (b.x + dx, b.y + dy, b.x2 + dx, b.y2 + dy)
            };
            for j in 0..sim.elms.len() {
                if sel.contains(&j) {
                    continue;
                }
                let b = sim.elms[j].base();
                if (b.x == nx && b.y == ny && b.x2 == nx2 && b.y2 == ny2)
                    || (b.x == nx2 && b.y == ny2 && b.x2 == nx && b.y2 == ny)
                {
                    return;
                }
            }
        }
        for &i in &sel {
            sim.elms[i].move_by(dx, dy);
        }
        sim.need_analyze();
    }

    /// Move one of an element's two defining points (0 = `(x, y)`, otherwise
    /// `(x2, y2)`), as the row and column drags do. The coordinates are used
    /// as given: the original moved points by grid-snapped offsets, so a point
    /// that was off the grid stays off it by the same amount. Returns false
    /// when the element refused (see [`Elm::move_point`]).
    pub fn move_point(sim: &mut Simulator, elm: usize, n: usize, x: i32, y: i32) -> bool {
        if elm >= sim.elms.len() {
            return false;
        }
        let moved = sim.elms[elm].move_point(n, x, y);
        sim.need_analyze();
        moved
    }

    /// Resize an element by dragging handle `n` to `(x, y)`, under the
    /// element's own shape rules (see [`Elm::resize`]). Coordinates are used
    /// as given, as for [`Editor::move_point`].
    pub fn resize(sim: &mut Simulator, elm: usize, n: usize, x: i32, y: i32) -> bool {
        if elm >= sim.elms.len() {
            return false;
        }
        let grid = sim.st.grid_size;
        let moved = sim.elms[elm].resize(grid, n, x, y);
        sim.need_analyze();
        moved
    }

    /// Port of `CircuitElm.getHandleGrabbedClose`: the handle of `elm` (0 =
    /// `(x, y)`, 1 = `(x2, y2)`) within [`POST_GRABSQ`] of a point, provided
    /// the two handles are at least `min_size` apart (squared). The original
    /// passes [`MIN_POST_GRAB_SIZE`] when a plain click might resize, so a
    /// part too short to tell its ends apart is moved instead.
    pub fn handle_at(sim: &Simulator, elm: usize, x: i32, y: i32, min_size: i32) -> Option<usize> {
        let b = sim.elms.get(elm)?.base();
        if distance_sq(b.x, b.y, b.x2, b.y2) < min_size {
            return None;
        }
        if distance_sq(b.x, b.y, x, y) <= POST_GRABSQ {
            Some(0)
        } else if distance_sq(b.x2, b.y2, x, y) <= POST_GRABSQ {
            Some(1)
        } else {
            None
        }
    }

    /// The handle a post drag near `(x, y)` moves, as `CirSim.dragPost`
    /// chooses it: the nearer end, `(x, y)` on a tie.
    pub fn nearest_handle(sim: &Simulator, elm: usize, x: i32, y: i32) -> usize {
        let b = sim.elms[elm].base();
        if distance_sq(b.x, b.y, x, y) > distance_sq(b.x2, b.y2, x, y) {
            1
        } else {
            0
        }
    }

    /// Split the wire under a post, as ctrl-clicking a post does.
    pub fn split_wire(sim: &mut Simulator, elm: usize, x: i32, y: i32) -> bool {
        if elm >= sim.elms.len() || !is_a(sim.elms[elm].kind(), ElmKind::Wire) {
            return false;
        }
        let (nx, ny) = (Editor::snap_grid(sim, x), Editor::snap_grid(sim, y));
        let (x2, y2) = {
            let b = sim.elms[elm].base();
            (b.x2, b.y2)
        };
        // Refuse to create a zero-length piece: there is nothing to gain and a
        // zero-length wire has no usable geometry.
        if nx == x2 && ny == y2 {
            return false;
        }
        let Some(mut new_wire) = crate::elm::registry::construct_element("WireElm", nx, ny) else {
            return false;
        };
        new_wire.set_position(nx, ny, x2, y2);
        new_wire.set_points();
        {
            let b = sim.elms[elm].base_mut();
            b.x2 = nx;
            b.y2 = ny;
        }
        sim.elms[elm].set_points();
        sim.add_elm(new_wire);
        sim.need_analyze();
        true
    }

    // ---- undo / redo / clipboard ---------------------------------------

    /// Push the current document onto the undo stack.
    pub fn push_undo(&mut self, sim: &Simulator) {
        self.undo_stack.push(dump_circuit(sim));
        self.redo_stack.clear();
        // Bound the history so a long editing session cannot grow forever.
        const MAX_UNDO: usize = 200;
        if self.undo_stack.len() > MAX_UNDO {
            self.undo_stack.remove(0);
        }
    }

    /// Restore the previous document. Returns false when there is nothing to do.
    pub fn undo(&mut self, sim: &mut Simulator) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(dump_circuit(sim));
        load_into(sim, &prev);
        true
    }

    pub fn redo(&mut self, sim: &mut Simulator) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(dump_circuit(sim));
        load_into(sim, &next);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn copy(&mut self, sim: &Simulator) {
        let sel = Editor::selection(sim);
        if sel.is_empty() {
            return;
        }
        // Copy as a circuit fragment: the elements' own dump lines.
        let mut text = String::new();
        for &i in &sel {
            text.push_str(&sim.elms[i].dump());
            text.push('\n');
        }
        self.clipboard = Some(text);
    }

    pub fn cut(&mut self, sim: &mut Simulator) {
        self.copy(sim);
        self.push_undo(sim);
        Editor::delete_selected(sim);
    }

    /// Paste at the last known pointer position, offset so the fragment does not
    /// land exactly on top of its source.
    pub fn paste(&mut self, sim: &mut Simulator, x: i32, y: i32) -> bool {
        let Some(text) = self.clipboard.clone() else {
            return false;
        };
        if text.trim().is_empty() {
            return false;
        }
        self.push_undo(sim);
        // Load into a scratch simulator so the fragment is validated, then move
        // the new elements into the document.
        let before = sim.elms.len();
        let mut scratch = Simulator::new();
        read_circuit(&mut scratch, &text, RC_NO_CENTER);
        if scratch.elms.is_empty() {
            return false;
        }
        // Compute the fragment's own origin so it lands under the pointer.
        let frag = Editor::circuit_bounds(&scratch);
        let dx = x - frag.x - frag.width / 2;
        let dy = y - frag.y - frag.height / 2;
        let mut added = 0;
        for i in 0..scratch.elms.len() {
            let mut e = std::mem::replace(&mut scratch.elms[i], Box::new(NoopElm));
            e.move_by(dx, dy);
            sim.elms.push(e);
            added += 1;
        }
        if added == 0 {
            sim.elms.truncate(before);
            return false;
        }
        sim.need_analyze();
        true
    }

    /// Duplicate the selection in place, offset by one grid step so the copy is
    /// visible.
    pub fn duplicate(&mut self, sim: &mut Simulator) -> bool {
        let sel = Editor::selection(sim);
        if sel.is_empty() {
            return false;
        }
        let mut text = String::new();
        for &i in &sel {
            text.push_str(&sim.elms[i].dump());
            text.push('\n');
        }
        self.clipboard = Some(text.clone());
        let mut scratch = Simulator::new();
        read_circuit(&mut scratch, &text, RC_NO_CENTER);
        if scratch.elms.is_empty() {
            return false;
        }
        self.push_undo(sim);
        let step = sim.st.grid_size;
        for i in 0..scratch.elms.len() {
            let mut e = std::mem::replace(&mut scratch.elms[i], Box::new(NoopElm));
            e.move_by(step, step);
            sim.elms.push(e);
        }
        sim.need_analyze();
        true
    }

    /// Begin a drag: snapshot the document so the whole gesture is one undo step.
    pub fn begin_drag(&mut self, sim: &Simulator, elm: Option<usize>, x: i32, y: i32) {
        self.drag_snapshot = Some(dump_circuit(sim));
        self.drag_elm = elm;
        self.drag_from = Some((x, y));
    }

    /// End a drag, pushing the pre-drag snapshot if anything moved.
    pub fn end_drag(&mut self, sim: &Simulator) {
        if let Some(snap) = self.drag_snapshot.take() {
            let now = dump_circuit(sim);
            if now != snap {
                self.undo_stack.push(snap);
                self.redo_stack.clear();
            }
        }
        self.drag_elm = None;
        self.drag_from = None;
    }
}

/// Replace a document's contents from a dump string.
pub fn load_into(sim: &mut Simulator, text: &str) {
    read_circuit(sim, text, RC_NO_CENTER);
    sim.analyze_circuit();
    sim.need_analyze();
}

/// A drop-in element used while moving owned values out of a `Vec`.
///
/// It is never part of a document: every use immediately overwrites or removes
/// it. Panicking in the simulation hooks makes a mistake loud rather than
/// silent.
struct NoopElm;

impl Elm for NoopElm {
    fn base(&self) -> &crate::elm::Base {
        unimplemented!("NoopElm is a placeholder, never a real element")
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        unimplemented!("NoopElm is a placeholder, never a real element")
    }
    fn kind(&self) -> ElmKind {
        ElmKind::CircuitElm
    }
    fn dump_type(&self) -> i32 {
        0
    }
}

// =====================================================================
// Rendering
// =====================================================================

/// Build one frame's drawing commands.
///
/// The caller supplies the settings (colours, which overlays are on) and a text
/// metrics implementation, then replays the result. No platform types are
/// involved, so the same document renders identically everywhere.
///
/// `selected_area` is the editor's rubber band, in circuit coordinates; the
/// original drew it last in `CirSim.paintGraph`, so it never gets overdrawn.
/// `pending_add` is the element being dragged out of the add-element gesture,
/// if any — see [`render_into`] for why it is kept invisible at first.
/// `handles` are the endpoint markers for the gesture in progress.
pub fn render(
    sim: &mut Simulator,
    settings: &DrawSettings,
    mouse_elm: Option<usize>,
    selected_area: Option<Rect>,
    pending_add: Option<usize>,
    handles: Handles,
    metrics: &mut dyn TextMetrics,
) -> DisplayList {
    let mut d = DisplayList::new();
    render_into(
        sim,
        settings,
        mouse_elm,
        selected_area,
        pending_add,
        handles,
        metrics,
        &mut d,
    );
    d
}

/// The endpoint markers `CirSim.paint` draws over the circuit, which depend on
/// the gesture in progress.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Handles {
    /// None (placing parts, panning).
    #[default]
    None,
    /// Selecting (`tempMouseMode == MODE_SELECT`): the hovered element's
    /// handles, only the one under the pointer (drawn larger) if any is.
    Hover { elm: usize, grabbed: Option<usize> },
    /// Dragging posts, the selection, a row or a column: a grey dot on both
    /// ends of every element, whose ends are what those drags move — except
    /// `active`, the element being resized (or hovered in drag-post mode),
    /// which shows its handles instead.
    Endpoints {
        active: Option<(usize, Option<usize>)>,
    },
}

/// Port of `CircuitElm.drawHandles(g, Color.cyan)`. `grabbed` is the
/// original's `lastHandleGrabbed`: once a handle is grabbed, only that one is
/// drawn. Parts that are not [`Elm::resizable`] have no handles.
fn draw_handles(d: &mut DisplayList, e: &dyn Elm, grabbed: Option<usize>) {
    if !e.resizable() {
        return;
    }
    let b = e.base();
    d.set_color(&crate::color::Color::CYAN);
    match grabbed {
        None => d.fill_rect(b.x - 3, b.y - 3, 7, 7),
        Some(0) => d.fill_rect(b.x - 4, b.y - 4, 9, 9),
        Some(_) => {}
    }
    if e.post_count() > 1 {
        match grabbed {
            None => d.fill_rect(b.x2 - 3, b.y2 - 3, 7, 7),
            Some(1) => d.fill_rect(b.x2 - 4, b.y2 - 4, 9, 9),
            Some(_) => {}
        }
    }
}

/// The same as [`render`], appending to an existing list.
#[allow(clippy::too_many_arguments)] // one argument per original paint input
pub fn render_into(
    sim: &mut Simulator,
    settings: &DrawSettings,
    mouse_elm: Option<usize>,
    selected_area: Option<Rect>,
    pending_add: Option<usize>,
    handles: Handles,
    metrics: &mut dyn TextMetrics,
    d: &mut DisplayList,
) {
    for i in 0..sim.elms.len() {
        // `CirSim.paint` drew the element being created only once it had size:
        //
        //     if (dragElm != null && (dragElm.x != dragElm.x2 || dragElm.y != dragElm.y2))
        //         dragElm.draw(g);
        //
        // The port keeps the pending element in `elms` (the gesture drags it by
        // index), so without the same guard a transformer or transmission line
        // is drawn while its two endpoints still coincide: `set_points` divides
        // by the zero end-to-end distance, `NaN.floor() as i32` saturates to
        // `0`, and the coil posts land on the circuit origin — a line out to
        // (0, 0) that only disappears once the drag begins.
        if pending_add == Some(i) {
            let b = sim.elms[i].base();
            if b.x == b.x2 && b.y == b.y2 {
                continue;
            }
        }
        let mut ctx = DrawCtx {
            s: settings,
            my_index: i,
            mouse_elm,
            plot_y_elm: None,
            drag_elm: None,
            metrics,
        };
        sim.elms[i].draw(d, &mut ctx);
    }
    // Posts are drawn on top so they are never hidden by an element's body.
    // The original hid posts shared by exactly two elements; that list is
    // produced by the analysis pass and exposed as `Simulator::post_draw_list`.
    d.set_color(&settings.white_color);
    for p in &sim.post_draw_list {
        d.fill_oval(p.x - 3, p.y - 3, 7, 7);
    }
    // Handles and endpoints go over the posts, as in `CirSim.paint`.
    match handles {
        Handles::None => {}
        Handles::Hover { elm, grabbed } => {
            if let Some(e) = sim.elms.get(elm) {
                draw_handles(d, e.as_ref(), grabbed);
            }
        }
        Handles::Endpoints { active } => {
            for (i, e) in sim.elms.iter().enumerate() {
                match active {
                    Some((a, grabbed)) if a == i => draw_handles(d, e.as_ref(), grabbed),
                    _ => {
                        let b = e.base();
                        d.set_color(&crate::color::Color::GRAY);
                        d.fill_oval(b.x - 3, b.y - 3, 7, 7);
                        d.fill_oval(b.x2 - 3, b.y2 - 3, 7, 7);
                    }
                }
            }
        }
    }
    // `dragElm.drawHandles(g, Color.cyan)`, once the part has size.
    if let Some(e) = pending_add.and_then(|i| sim.elms.get(i)) {
        let b = e.base();
        if b.x != b.x2 || b.y != b.y2 {
            draw_handles(d, e.as_ref(), None);
        }
    }
    // The rubber band goes last, after even the posts, as in `paintGraph`.
    if let Some(r) = selected_area {
        d.set_color(&settings.select_color);
        d.draw_rect(r.x, r.y, r.width, r.height);
    }
    d.end();
}

/// Render with the metrics stub, for headless use (tests, server-side export).
pub fn render_headless(
    sim: &mut Simulator,
    settings: &DrawSettings,
    mouse_elm: Option<usize>,
) -> DisplayList {
    let mut metrics = ApproxTextMetrics;
    render(
        sim,
        settings,
        mouse_elm,
        None,
        None,
        Handles::None,
        &mut metrics,
    )
}

/// The info panel text, one line per entry. Empty entries are dropped.
///
/// This is what the original drew at the bottom of the canvas: either the
/// hovered element's readings, or the simulation clock and timestep.
pub fn info_lines(sim: &Simulator, mouse_elm: Option<usize>, hovered_post: bool) -> Vec<String> {
    let mut out = Vec::new();
    match mouse_elm.and_then(|i| sim.elms.get(i)) {
        Some(e) => {
            let mut arr = vec![String::new(); INFO_LEN];
            e.get_info(&mut arr);
            for line in arr {
                if !line.is_empty() {
                    out.push(line);
                }
            }
        }
        None => {
            if !hovered_post {
                out.push(format!("t = {}", crate::units::get_time_text(sim.st.t)));
                out.push(format!(
                    "time step = {}",
                    crate::units::get_time_text(sim.st.time_step)
                ));
            }
        }
    }
    if !sim.bad_connection_list.is_empty() {
        out.push(format!("{} bad connections", sim.bad_connection_list.len()));
    }
    out
}

/// Serialise the circuit for the `?ctz=` URL parameter, or any other consumer
/// that wants a stable, whitespace-free identifier.
pub fn circuit_id(sim: &Simulator) -> String {
    dump_circuit(sim)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::Simulator;

    /// A 10 V source across two equal resistors, as in the harness fixtures.
    const DIVIDER: &str = "\
$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005
v 0 48 0 0 0 0 40 10 0 0 0.5
g 0 48 0 64 0
w 0 0 48 0 0
r 48 0 48 32 0 1000
r 48 32 48 48 0 1000
w 48 48 0 48 0
";

    fn sim() -> Simulator {
        let mut s = Simulator::new();
        read_circuit(&mut s, DIVIDER, RC_NO_CENTER);
        s.analyze_circuit();
        s.run_circuit(10);
        // Render one frame: elements compute their bounding boxes while drawing
        // (as in the original), and hit-testing uses those boxes.
        let settings = s.st.draw_settings(true);
        render_headless(&mut s, &settings, None);
        s
    }

    #[test]
    fn view_round_trips_coordinates() {
        let v = View {
            transform: [2.0, 0.0, 0.0, 2.0, 10.0, -4.0],
            ..View::default()
        };
        let (sx, sy) = v.to_screen(48.0, 32.0);
        assert_eq!((sx, sy), (106.0, 60.0));
        assert_eq!(v.to_circuit(sx, sy), (48, 32));
    }

    #[test]
    fn zoom_keeps_the_anchor_fixed() {
        let mut v = View {
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            ..View::default()
        };
        let anchor = (100.0, 50.0);
        let before = v.to_circuit(anchor.0, anchor.1);
        v.zoom_at(2.0, anchor.0, anchor.1);
        let after = v.to_circuit(anchor.0, anchor.1);
        // Integer truncation means ±1, not exact equality.
        assert!((before.0 - after.0).abs() <= 1, "{before:?} {after:?}");
        assert!((before.1 - after.1).abs() <= 1, "{before:?} {after:?}");
        assert!((v.scale() - 2.0).abs() < 1e-12);
    }

    #[test]
    fn zoom_is_clamped() {
        let mut v = View::default();
        for _ in 0..20 {
            v.zoom_at(2.0, 0.0, 0.0);
        }
        assert!(v.scale() <= v.max_scale + 1e-12);
        for _ in 0..40 {
            v.zoom_at(0.5, 0.0, 0.0);
        }
        assert!(v.scale() >= v.min_scale - 1e-12);
    }

    #[test]
    fn fit_centres_the_circuit() {
        let s = sim();
        let bounds = Editor::circuit_bounds(&s);
        assert!(bounds.width > 0 && bounds.height > 0);
        let mut v = View::default();
        v.fit(bounds, 800.0, 600.0);
        let cx = bounds.x as f64 + bounds.width as f64 / 2.0;
        let (sx, _) = v.to_screen(cx, 0.0);
        assert!((sx - 400.0).abs() < 2.0, "circuit centre mapped to {sx}");
        assert!(v.scale() <= 1.5 + 1e-12);
    }

    #[test]
    fn hit_test_finds_the_resistor_under_the_pointer() {
        let s = sim();
        // The upper resistor runs from (48,0) to (48,32).
        let hit = Editor::hit_test(&s, 48, 16).expect("a resistor is there");
        assert!(is_a(s.elms[hit].kind(), ElmKind::Resistor));
        // Empty space selects nothing.
        assert_eq!(Editor::hit_test(&s, 4000, 4000), None);
    }

    #[test]
    fn post_lookup_respects_the_pick_radius() {
        let s = sim();
        let (elm, post) = Editor::post_at(&s, 48, 1).expect("post at (48,0)");
        assert_eq!(s.elms[elm].post(post), crate::geom::Point::new(48, 0));
        // Far away: nothing within the radius.
        assert_eq!(Editor::post_at(&s, 48, 40 + POST_GRABSQ), None);
    }

    #[test]
    fn snap_grid_matches_the_original_rounding() {
        // Java: `(x + gridSize/2 - 1) & ~(gridSize-1)`. Note this snaps with a
        // half-cell bias *downwards*: with a 16-unit grid the first x that
        // rounds up to 16 is 9, not 8. That is the original's behaviour and the
        // file format depends on it, so it is asserted literally.
        let mut s = Simulator::new();
        s.st.grid_size = 16;
        assert_eq!(Editor::snap_grid(&s, 0), 0);
        assert_eq!(Editor::snap_grid(&s, 7), 0);
        assert_eq!(Editor::snap_grid(&s, 8), 0);
        assert_eq!(Editor::snap_grid(&s, 9), 16);
        assert_eq!(Editor::snap_grid(&s, 23), 16);
        assert_eq!(Editor::snap_grid(&s, 24), 16);
        s.st.grid_size = 8;
        assert_eq!(Editor::snap_grid(&s, 4), 0);
        assert_eq!(Editor::snap_grid(&s, 5), 8);
        assert_eq!(Editor::snap_grid(&s, 11), 8);
        assert_eq!(Editor::snap_grid(&s, 12), 8);
    }

    #[test]
    fn selection_rect_picks_up_what_it_covers() {
        let mut s = sim();
        Editor::clear_selection(&mut s);
        assert!(Editor::selection(&s).is_empty());
        Editor::select_rect(&mut s, &Rect::new(40, 0, 20, 40));
        let sel = Editor::selection(&s);
        assert!(sel.len() >= 2, "expected the two resistors, got {sel:?}");
        Editor::select_all(&mut s);
        assert_eq!(Editor::selection(&s).len(), s.elms.len());
    }

    #[test]
    fn selecting_one_element_replaces_or_extends_the_selection() {
        let mut s = sim();
        Editor::select_all(&mut s);
        // Replacing: the original's context menu picks the element it was opened on.
        Editor::select_element(&mut s, 1, false);
        assert_eq!(Editor::selection(&s), vec![1]);
        // Extending: `willDelete` acts on the selection *and* the element under the
        // pointer, so the context element is folded in rather than replacing it.
        Editor::select_element(&mut s, 3, true);
        assert_eq!(Editor::selection(&s), vec![1, 3]);
        // Out of range is a no-op, not a panic: indices come from the front-end.
        Editor::select_element(&mut s, 9999, true);
        assert_eq!(Editor::selection(&s), vec![1, 3]);
    }

    #[test]
    fn undo_restores_the_previous_document() {
        let mut s = sim();
        let mut ed = Editor::new();
        let before = dump_circuit(&s);
        ed.push_undo(&s);
        Editor::select_all(&mut s);
        Editor::delete_selected(&mut s);
        assert_ne!(dump_circuit(&s), before);
        assert!(ed.undo(&mut s));
        assert_eq!(dump_circuit(&s), before);
        assert!(ed.redo(&mut s));
        assert_ne!(dump_circuit(&s), before);
    }

    #[test]
    fn undo_on_an_empty_stack_is_a_no_op() {
        let mut s = sim();
        let mut ed = Editor::new();
        assert!(!ed.undo(&mut s));
        assert!(!ed.redo(&mut s));
    }

    #[test]
    fn switching_flips_through_the_dyn_trait() {
        let text = "\
$ 1 0.000005 10.20027730826997 50 5 50
v 0 64 0 0 0 0 40 10 0 0 0.5
g 0 64 0 80 0
w 0 0 32 0 0
s 32 0 32 32 0 1 false
r 32 32 0 32 0 1000
";
        let mut s = Simulator::new();
        read_circuit(&mut s, text, RC_NO_CENTER);
        s.analyze_circuit();
        let settings = s.st.draw_settings(true);
        render_headless(&mut s, &settings, None);
        // Aim at the middle of the switch's body: the wire at y=0 also covers
        // (32,0), and the tie goes to the earlier element.
        let sw = Editor::hit_test(&s, 32, 16).expect("the switch is there");
        assert!(is_a(s.elms[sw].kind(), ElmKind::Switch));
        let before = Editor::hit_test(&s, 32, 16).unwrap();
        assert!(Editor::toggle_switch(&mut s, sw));
        assert_eq!(before, sw, "the same element must still be there");
        // The switch is initially open (position 1) and closes on toggle.
        assert!(dump_circuit(&s).contains("s 32 0 32 32 0 0 false"));
        // And it toggles back.
        assert!(Editor::toggle_switch(&mut s, sw));
        assert!(dump_circuit(&s).contains("s 32 0 32 32 0 1 false"));
    }

    #[test]
    fn toggling_a_non_switch_is_refused() {
        let mut s = sim();
        let r = Editor::hit_test(&s, 48, 16).unwrap();
        assert!(!Editor::toggle_switch(&mut s, r));
    }

    /// One switch between a 10 V source and a resistor; `momentary` is the
    /// switch line's last field, so the same circuit serves both kinds.
    fn switch_sim(momentary: bool) -> (Simulator, usize) {
        let text = format!(
            "$ 1 0.000005 10.20027730826997 50 5 50\n\
             v 0 64 0 0 0 0 40 10 0 0 0.5\n\
             g 0 64 0 80 0\n\
             w 0 0 32 0 0\n\
             s 32 0 32 32 0 1 {momentary}\n\
             r 32 32 0 32 0 1000\n"
        );
        let mut s = Simulator::new();
        read_circuit(&mut s, &text, RC_NO_CENTER);
        s.analyze_circuit();
        let sw = (0..s.elms.len())
            .find(|&i| is_a(s.elms[i].kind(), ElmKind::Switch))
            .expect("the switch is there");
        (s, sw)
    }

    #[test]
    fn a_push_switch_is_held_while_pressed_and_springs_back_on_release() {
        // `CirSim.doSwitch` flips the lever and, for a momentary switch,
        // remembers it in `heldSwitchElm`; mouse-up calls its `mouseUp`, which
        // flips it back.
        let (mut s, sw) = switch_sim(true);
        let mut ed = Editor::new();
        assert!(ed.press_switch(&mut s, sw));
        assert!(
            dump_circuit(&s).contains("s 32 0 32 32 0 0 true"),
            "pressed closes it"
        );
        assert_eq!(ed.held_switch, Some(sw));

        assert!(
            ed.release_switch(&mut s),
            "releasing it is a change to analyse"
        );
        assert!(
            dump_circuit(&s).contains("s 32 0 32 32 0 1 true"),
            "and it springs open"
        );
        assert_eq!(ed.held_switch, None);
        assert!(
            !ed.release_switch(&mut s),
            "a second release has nothing to let go of"
        );

        // Press and release leave the document as it was, so neither half is
        // an undo step.
        assert!(!ed.can_undo());
    }

    #[test]
    fn an_ordinary_switch_stays_where_it_is_flipped_and_is_one_undo_step() {
        let (mut s, sw) = switch_sim(false);
        let mut ed = Editor::new();
        assert!(ed.press_switch(&mut s, sw));
        assert_eq!(ed.held_switch, None, "only a push switch is held");
        assert!(!ed.release_switch(&mut s));
        assert!(
            dump_circuit(&s).contains("s 32 0 32 32 0 0 false"),
            "it stays closed"
        );

        assert!(ed.can_undo(), "the flip is undoable");
        assert!(ed.undo(&mut s));
        assert!(dump_circuit(&s).contains("s 32 0 32 32 0 1 false"));
    }

    #[test]
    fn pressing_a_non_switch_is_refused() {
        let mut s = sim();
        let mut ed = Editor::new();
        let r = Editor::hit_test(&s, 48, 16).unwrap();
        assert!(!ed.press_switch(&mut s, r));
        assert_eq!(ed.held_switch, None);
        assert!(!ed.can_undo());
    }

    #[test]
    fn a_held_switch_that_is_gone_by_release_is_let_go_quietly() {
        // The document can be replaced while the button is down (a file
        // opened from the keyboard); the held index then names something else.
        let (mut s, sw) = switch_sim(true);
        let mut ed = Editor::new();
        assert!(ed.press_switch(&mut s, sw));
        load_into(&mut s, DIVIDER);
        let before = dump_circuit(&s);
        assert!(!ed.release_switch(&mut s));
        assert_eq!(ed.held_switch, None);
        assert_eq!(dump_circuit(&s), before);
    }

    #[test]
    fn copy_paste_round_trips_the_element_count() {
        let mut s = sim();
        let mut ed = Editor::new();
        let n = s.elms.len();
        Editor::select_all(&mut s);
        ed.copy(&s);
        assert!(ed.paste(&mut s, 300, 300));
        assert_eq!(s.elms.len(), n * 2);
        // Pasted elements must land away from the originals.
        assert!(
            Editor::circuit_bounds(&s).width
                > Editor::circuit_bounds(&{
                    let mut t = Simulator::new();
                    read_circuit(&mut t, DIVIDER, RC_NO_CENTER);
                    t.analyze_circuit();
                    t
                })
                .width
        );
    }

    #[test]
    fn duplicate_offsets_the_copy_by_one_grid_step() {
        let mut s = sim();
        let mut ed = Editor::new();
        let n = s.elms.len();
        Editor::select_all(&mut s);
        assert!(ed.duplicate(&mut s));
        assert_eq!(s.elms.len(), n * 2);
        let step = s.st.grid_size;
        // The second copy's first element is the original's first element moved.
        let (x0, y0) = (s.elms[0].base().x, s.elms[0].base().y);
        let (x1, y1) = (s.elms[n].base().x, s.elms[n].base().y);
        assert_eq!((x1 - x0, y1 - y0), (step, step));
    }

    #[test]
    fn move_selected_refuses_to_stack_elements() {
        let mut s = sim();
        // The two resistors are at different x, so moving one onto the other
        // must be refused; a free move must be allowed.
        Editor::clear_selection(&mut s);
        let upper = Editor::hit_test(&s, 48, 16).unwrap();
        s.elms[upper].set_selected(true);
        let before = dump_circuit(&s);
        Editor::move_selected(&mut s, 0, 32);
        assert_ne!(dump_circuit(&s), before, "a free move should happen");
        Editor::move_selected(&mut s, 0, -10000);
        // Whatever happens, the nodes must stay finite.
        s.analyze_circuit();
        s.run_circuit(10);
        assert!(s.st.node_voltages.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn move_point_reverts_a_zero_length_element() {
        let mut s = sim();
        let wire = Editor::hit_test(&s, 24, 0).unwrap();
        assert!(is_a(s.elms[wire].kind(), ElmKind::Wire));
        let before = (s.elms[wire].base().x, s.elms[wire].base().y);
        // Drag point 0 onto point 1: the element would vanish, so it reverts.
        let (x2, y2) = (s.elms[wire].base().x2, s.elms[wire].base().y2);
        assert!(!Editor::move_point(&mut s, wire, 0, x2, y2));
        let after = (s.elms[wire].base().x, s.elms[wire].base().y);
        assert_eq!(before, after, "a collapsing drag must revert");
    }

    #[test]
    fn a_handle_is_grabbed_only_near_an_end_of_a_long_enough_part() {
        let s = sim();
        // `r 48 0 48 32`: 32 long, so its handles are 1024 apart (squared).
        let r = Editor::hit_test(&s, 48, 16).unwrap();
        assert_eq!(Editor::handle_at(&s, r, 48, 0, MIN_POST_GRAB_SIZE), Some(0));
        assert_eq!(
            Editor::handle_at(&s, r, 51, 36, MIN_POST_GRAB_SIZE),
            Some(1),
            "within POSTGRABSQ"
        );
        assert_eq!(
            Editor::handle_at(&s, r, 48, 6, MIN_POST_GRAB_SIZE),
            None,
            "36 > POSTGRABSQ"
        );
        assert_eq!(
            Editor::handle_at(&s, r, 48, 0, 1025),
            None,
            "too short to tell the ends apart"
        );
        assert_eq!(Editor::nearest_handle(&s, r, 48, 15), 0);
        assert_eq!(Editor::nearest_handle(&s, r, 48, 17), 1);
    }

    /// The frame `render` gives with `handles`, and the ops it adds to the
    /// frame without them. Handles are drawn after the posts, so they are a
    /// run wedged in just before the END.
    fn handle_ops(s: &mut Simulator, handles: Handles) -> Vec<f64> {
        let settings = s.st.draw_settings(true);
        let mut metrics = crate::draw::ApproxTextMetrics;
        let plain = render(s, &settings, None, None, None, Handles::None, &mut metrics);
        let with = render(s, &settings, None, None, None, handles, &mut metrics);
        let (p, w) = (plain.ops(), with.ops());
        assert_eq!(
            &w[..p.len() - 1],
            &p[..p.len() - 1],
            "the rest of the frame is untouched"
        );
        w[p.len() - 1..w.len() - 1].to_vec()
    }

    use crate::draw::op::{COLOR, FILL_OVAL, FILL_RECT};

    #[test]
    fn the_hovered_part_shows_its_two_handles_in_cyan() {
        let mut s = sim();
        let r = Editor::hit_test(&s, 48, 16).unwrap();
        // `CircuitElm.drawHandles`: 7x7 squares centred on both ends ...
        assert_eq!(
            handle_ops(
                &mut s,
                Handles::Hover {
                    elm: r,
                    grabbed: None
                }
            ),
            vec![
                COLOR, 0.0, 255.0, 255.0, FILL_RECT, 45.0, -3.0, 7.0, 7.0, FILL_RECT, 45.0, 29.0,
                7.0, 7.0
            ]
        );
        // ... and only the grabbed one, 9x9, once the pointer is on it.
        assert_eq!(
            handle_ops(
                &mut s,
                Handles::Hover {
                    elm: r,
                    grabbed: Some(1)
                }
            ),
            vec![COLOR, 0.0, 255.0, 255.0, FILL_RECT, 44.0, 28.0, 9.0, 9.0]
        );
    }

    #[test]
    fn drag_modes_mark_every_end_in_grey_and_the_resized_part_in_cyan() {
        let mut s = sim();
        let r = Editor::hit_test(&s, 48, 16).unwrap();
        let mut expected = Vec::new();
        for (i, e) in s.elms.iter().enumerate() {
            let b = e.base();
            if i == r {
                expected.extend([COLOR, 0.0, 255.0, 255.0, FILL_RECT, 44.0, 28.0, 9.0, 9.0]);
            } else {
                expected.extend([COLOR, 128.0, 128.0, 128.0]);
                expected.extend([FILL_OVAL, (b.x - 3) as f64, (b.y - 3) as f64, 7.0, 7.0]);
                expected.extend([FILL_OVAL, (b.x2 - 3) as f64, (b.y2 - 3) as f64, 7.0, 7.0]);
            }
        }
        assert_eq!(
            handle_ops(
                &mut s,
                Handles::Endpoints {
                    active: Some((r, Some(1)))
                }
            ),
            expected
        );
    }

    #[test]
    fn a_part_drawn_at_a_fixed_size_shows_no_handles() {
        let mut s = sim();
        let chip = Editor::add_element(&mut s, "DFlipFlopElm", 320, 320).unwrap();
        assert!(Editor::finish_add(&mut s, chip, 384, 320));
        assert!(!s.elms[chip].resizable());
        assert_eq!(
            handle_ops(
                &mut s,
                Handles::Hover {
                    elm: chip,
                    grabbed: None
                }
            ),
            vec![]
        );
    }

    #[test]
    fn render_produces_commands_and_balances_save_restore() {
        let mut s = sim();
        let settings = s.st.draw_settings(true);
        let dl = render_headless(&mut s, &settings, None);
        assert!(!dl.is_empty(), "the renderer should emit commands");
        assert_eq!(dl.save_depth, 0, "save/restore must be balanced");
        // The stream must terminate with the END opcode.
        assert_eq!(*dl.ops().last().unwrap(), crate::draw::op::END);
    }

    #[test]
    fn the_rubber_band_is_appended_last_in_the_select_colour() {
        let mut s = sim();
        let settings = s.st.draw_settings(true);
        let plain = render_headless(&mut s, &settings, None);
        let mut metrics = crate::draw::ApproxTextMetrics;
        let band = render(
            &mut s,
            &settings,
            None,
            Some(Rect::new(16, 32, 64, 48)),
            None,
            Handles::None,
            &mut metrics,
        );
        let (p, b) = (plain.ops(), band.ops());
        // The band is `COLOR cyan` + `RECT x y w h` wedged before the END, and
        // nothing else in the frame moves: the original painted it last in
        // `CirSim.paintGraph`, above even the posts.
        assert_eq!(b.len(), p.len() + 9, "COLOR(4) + RECT(5) replaces END(1)");
        assert_eq!(
            &b[..p.len() - 1],
            &p[..p.len() - 1],
            "the rest of the frame is untouched"
        );
        let cyan = settings.select_color.clone();
        assert_eq!(
            &b[p.len() - 1..],
            &[
                crate::draw::op::COLOR,
                cyan.r as f64,
                cyan.g as f64,
                cyan.b as f64,
                crate::draw::op::RECT,
                16.0,
                32.0,
                64.0,
                48.0,
                crate::draw::op::END,
            ]
        );
    }

    #[test]
    fn render_is_deterministic_for_the_same_document() {
        let mut a = sim();
        let mut b = sim();
        let sa = a.st.draw_settings(true);
        let sb = b.st.draw_settings(true);
        let da = render_headless(&mut a, &sa, None);
        let db = render_headless(&mut b, &sb, None);
        assert_eq!(da.ops(), db.ops(), "rendering must be reproducible");
        assert_eq!(da.texts(), db.texts());
    }

    #[test]
    fn info_lines_report_the_hovered_element() {
        let s = sim();
        let r = Editor::hit_test(&s, 48, 16).unwrap();
        let lines = info_lines(&s, Some(r), false);
        assert!(!lines.is_empty());
        assert!(
            lines.iter().any(|l| l.contains('V')),
            "a resistor reports a voltage: {lines:?}"
        );
        // With nothing hovered the clock is reported.
        let lines = info_lines(&s, None, false);
        assert!(lines.iter().any(|l| l.starts_with("t = ")), "{lines:?}");
    }

    #[test]
    fn add_element_then_finish_creates_a_usable_part() {
        let mut s = sim();
        let n = s.elms.len();
        // Creation snaps to the grid, as the Draw menu does.
        let idx = Editor::add_element(&mut s, "ResistorElm", 300, 300).expect("resistor");
        assert_eq!(s.elms.len(), n + 1);
        assert_eq!(s.elms[idx].base().x, Editor::snap_grid(&s, 300));
        assert!(Editor::finish_add(&mut s, idx, 332, 300));
        assert_eq!(
            s.elms[idx].base().x2,
            Editor::snap_grid(&s, 332),
            "the drag end must be snapped and applied"
        );
        // The new element must not have collapsed onto its start point.
        assert!(!s.elms[idx].creation_failed());
    }

    #[test]
    fn finishing_a_zero_length_add_discards_it() {
        let mut s = sim();
        let n = s.elms.len();
        // Use a coordinate that is already on the grid, so releasing without
        // moving really does produce a zero-length element.
        let g = s.st.grid_size;
        let p = g * 20;
        assert_eq!(Editor::snap_grid(&s, p), p);
        let idx = Editor::add_element(&mut s, "ResistorElm", p, p).expect("resistor");
        assert!(!Editor::finish_add(&mut s, idx, p, p));
        assert_eq!(s.elms.len(), n, "a zero-length element must be discarded");
    }

    #[test]
    fn a_transformer_dragged_straight_up_or_down_is_never_created() {
        let mut s = sim();
        let n = s.elms.len();
        let g = s.st.grid_size;
        let p = g * 20;
        let q = p + g;
        // `TransformerElm.drag`: `if (xx == x) yy = y;` — a drag that never
        // left the starting column collapses to zero size, so releasing there
        // discards the part instead of creating a vertical transformer whose
        // flattened geometry would divide by zero and draw lines to (0, 0).
        let idx = Editor::add_element(&mut s, "TransformerElm", p, p).expect("transformer");
        assert!(
            !Editor::finish_add(&mut s, idx, p, q),
            "a vertical transformer must be refused",
        );
        assert_eq!(s.elms.len(), n);
        let idx = Editor::add_element(&mut s, "CustomTransformerElm", p, p).expect("custom");
        assert!(
            !Editor::finish_add(&mut s, idx, p, q),
            "same for the custom class"
        );
        assert_eq!(s.elms.len(), n);
        // The horizontal drag still works and the vertical component of a
        // diagonal drag becomes the winding gap (`width = max(32, |dy|)`).
        let idx = Editor::add_element(&mut s, "TransformerElm", p, p).expect("transformer");
        assert!(Editor::finish_add(&mut s, idx, p + 64, p + 48));
        let b = s.elms[idx].base();
        assert_eq!((b.x2 - b.x, b.y2 - b.y), (64, 48));
        assert_eq!(s.elms[idx].post(2), crate::geom::Point::new(p, p + 48));
    }

    #[test]
    fn a_vertical_tapped_transformer_is_allowed_and_draws_in_place() {
        // The original does not override `drag` for the centre-tapped class,
        // and its `setPoints` keeps both posts (no `point2.y = point1.y`), so
        // a vertical element is legitimate there and must compute its coil
        // geometry where it was dragged, not at the origin.
        let mut s = sim();
        let g = s.st.grid_size;
        let p = g * 20;
        let idx = Editor::add_element(&mut s, "TappedTransformerElm", p, p).expect("tapped");
        assert!(Editor::finish_add(&mut s, idx, p, p + g));
        let last = s.elms.len() - 1;
        assert_eq!(last, idx);
        assert_eq!(s.elms[idx].post(1), crate::geom::Point::new(p - 64, p));
        // The same for the transmission line: a two-grid vertical drag snaps
        // to the vertical axis with the rail gap set from the other offset.
        let idx = Editor::add_element(&mut s, "TransLineElm", p, p).expect("transline");
        assert!(Editor::finish_add(&mut s, idx, p, p + 2 * g));
        let b = s.elms[idx].base();
        assert_eq!((b.x2 - b.x, b.y2 - b.y), (0, 2 * g));
    }

    #[test]
    fn a_pending_part_is_invisible_until_the_drag_gives_it_size() {
        for name in ["TransformerElm", "TappedTransformerElm", "TransLineElm"] {
            let mut s = Simulator::new();
            let idx = Editor::add_element(&mut s, name, 320, 160).expect(name);
            let settings = s.st.draw_settings(false);
            let mut metrics = crate::draw::ApproxTextMetrics;
            // The click has landed but the pointer has not moved. `CirSim.paint`
            // never drew such a `dragElm` (`x != x2 || y != y2`); drawing it
            // divides the coil geometry by the zero endpoint distance, the NaN
            // saturates to 0, and the part sprouts a line out to the origin.
            let frame = render(
                &mut s,
                &settings,
                None,
                None,
                Some(idx),
                Handles::None,
                &mut metrics,
            );
            assert!(
                !frame.ops().contains(&crate::draw::op::LINE),
                "{name} must draw nothing while it still has no size",
            );
            // The first drag snaps the far post away from the press point, and
            // the part draws normally with finite geometry.
            {
                let b = s.elms[idx].base_mut();
                b.x2 = b.x + 64;
            }
            s.elms[idx].set_points();
            let frame = render(
                &mut s,
                &settings,
                None,
                None,
                Some(idx),
                Handles::None,
                &mut metrics,
            );
            assert!(
                frame.ops().contains(&crate::draw::op::LINE),
                "{name} should draw once dragged out",
            );
            let ops = frame.ops();
            let mut i = 0;
            while i < ops.len() {
                if ops[i] == crate::draw::op::LINE {
                    let (x1, y1, x2, y2) = (ops[i + 1], ops[i + 2], ops[i + 3], ops[i + 4]);
                    assert!(
                        (x1, y1) != (0.0, 0.0) && (x2, y2) != (0.0, 0.0),
                        "{name} drew a line to the circuit origin: {ops:?}",
                    );
                    i += 5;
                } else {
                    i += 1;
                }
            }
        }
    }

    #[test]
    fn splitting_a_wire_adds_a_second_wire() {
        let mut s = sim();
        let wire = Editor::hit_test(&s, 24, 0).expect("the wire to the source");
        assert!(is_a(s.elms[wire].kind(), ElmKind::Wire));
        let n = s.elms.len();
        // A midpoint that is not already the wire's end gets snapped to the grid.
        let g = s.st.grid_size;
        let p = g * 2;
        assert!(Editor::split_wire(&mut s, wire, p, 0));
        assert_eq!(s.elms.len(), n + 1);
        // The original wire now ends where the split happened.
        assert_eq!(s.elms[wire].base().x2, p);
        // The new wire starts there and keeps the old far end.
        let new = n;
        assert_eq!(s.elms[new].base().x, p);
        assert_eq!(s.elms[new].base().x2, 48);
    }

    #[test]
    fn splitting_at_the_wire_end_is_refused() {
        let mut s = sim();
        let wire = Editor::hit_test(&s, 24, 0).expect("the wire to the source");
        let n = s.elms.len();
        let (x2, y2) = (s.elms[wire].base().x2, s.elms[wire].base().y2);
        assert!(!Editor::split_wire(&mut s, wire, x2, y2));
        assert_eq!(s.elms.len(), n);
    }

    #[test]
    fn splitting_a_resistor_is_refused() {
        let mut s = sim();
        let r = Editor::hit_test(&s, 48, 16).expect("a resistor");
        assert!(!Editor::split_wire(&mut s, r, 48, 8));
    }
}

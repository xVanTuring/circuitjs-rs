// SPDX-License-Identifier: GPL-2.0-or-later
//! Pointer and keyboard gestures, translated into core `Editor` calls.
//!
//! This is a derivative work of CircuitJS1 (Copyright (C) Paul Falstad and
//! Iain Sharp), which is GPL-2.0-or-later.
//!
//! The original handled all of this inside `CirSim`'s GWT event handlers, mixed
//! in with widget state and repaints. Here the same decisions are made from
//! plain numbers (`mods` is a bitmask, coordinates are screen pixels), and
//! every gesture ends with one undo entry and one re-analysis.
//!
//! The gesture is tracked separately from `Editor::mode`: a modifier key or a
//! click on a switch lever starts a drag that must not change the mode the user
//! chose in the toolbar. That split is the original's `tempMouseMode`.

use std::collections::HashMap;

use circuit_core::editor::{Editor, MouseMode, MIN_POST_GRAB_SIZE};

use crate::session::{rect_between, Gesture, ScrollSession, ScrollTable, Session};

/// `mods` bit flags, as documented in the binding.
pub const MOD_SHIFT: u32 = 1;
pub const MOD_CTRL: u32 = 2;
pub const MOD_ALT: u32 = 4;
pub const MOD_MIDDLE: u32 = 8;

/// Which class each printable character creates.
///
/// The original built this table by walking its Draw menus and recording every
/// element's `getShortcut()`; the list here is the ported subset, and
/// `the_shortcut_table_matches_the_core` checks it against the core rather than
/// trusting the transcription.
pub const SHORTCUTS: &[(char, &str)] = &[
    ('w', "WireElm"),
    ('r', "ResistorElm"),
    ('c', "CapacitorElm"),
    ('C', "PolarCapacitorElm"),
    ('L', "InductorElm"),
    ('g', "GroundElm"),
    ('t', "TextElm"),
    ('d', "DiodeElm"),
    ('z', "ZenerElm"),
    ('l', "LEDElm"),
    ('V', "RailElm"),
    ('s', "SwitchElm"),
    ('i', "LogicInputElm"),
    ('o', "LogicOutputElm"),
    ('a', "OpAmpElm"),
    ('A', "OpAmpSwapElm"),
    ('T', "TransformerElm"),
    ('X', "CustomTransformerElm"),
    ('R', "RelayElm"),
    ('1', "InverterElm"),
];

/// Class names to probe when checking the table for shortcuts that were not
/// transcribed — every name `elm::registry::construct_element` accepts.
#[cfg(test)]
pub(crate) const CONSTRUCTIBLE: &[&str] = &[
    "GroundElm",
    "ResistorElm",
    "RailElm",
    "SwitchElm",
    "PushSwitchElm",
    "Switch2Elm",
    "NTransistorElm",
    "TransistorElm",
    "PTransistorElm",
    "WireElm",
    "CapacitorElm",
    "PolarCapacitorElm",
    "InductorElm",
    "DCVoltageElm",
    "VoltageElm",
    "ACVoltageElm",
    "ACRailElm",
    "SquareRailElm",
    "VarRailElm",
    "ClockElm",
    "NoiseElm",
    "CurrentElm",
    "ProbeElm",
    "DiodeElm",
    "ZenerElm",
    "LEDElm",
    "NMosfetElm",
    "MosfetElm",
    "PMosfetElm",
    "InverterElm",
    "AndGateElm",
    "NandGateElm",
    "OrGateElm",
    "NorGateElm",
    "XorGateElm",
    "BoxElm",
    "TextElm",
    "LabeledNodeElm",
    "LogicInputElm",
    "LogicOutputElm",
    "OpAmpElm",
    "OpAmpSwapElm",
    "AnalogSwitchElm",
    "AnalogSwitch2Elm",
    "CC2Elm",
    "CC2NegElm",
    "TriStateElm",
    "SchmittElm",
    "InvertingSchmittElm",
    "VCVSElm",
    "VCCSElm",
    "CCVSElm",
    "CCCSElm",
    "DarlingtonElm",
    "NPNDarlingtonElm",
    "PNPDarlingtonElm",
    "ComparatorElm",
    "OTAElm",
    "OptocouplerElm",
    "OpAmpRealElm",
    "CustomCompositeElm",
    "PotElm",
    "TransformerElm",
    "TappedTransformerElm",
    "CustomTransformerElm",
    "TransLineElm",
    "RelayElm",
    "DCMotorElm",
    "FuseElm",
    "SparkGapElm",
    "MemristorElm",
    "JfetElm",
    "NJfetElm",
    "PJfetElm",
    "VaractorElm",
    "TunnelDiodeElm",
    "ThermistorNTCElm",
    "LDRElm",
    "LampElm",
    "OutputElm",
    "AudioOutputElm",
    "AudioInputElm",
];

/// The character → class table, as the session stores it.
pub fn shortcut_table() -> HashMap<char, &'static str> {
    SHORTCUTS.iter().copied().collect()
}

/// The resize handle of `elm` under a circuit coordinate, if it has one there.
///
/// Handles are the element's two defining points, `(x, y)` and `(x2, y2)`
/// (`CircuitElm.getHandleGrabbedClose`), not its pins: for a transistor or an
/// op-amp most pins are elsewhere, and treating a pin as a handle dragged the
/// far point to the pointer and skewed the part. The two points must be far
/// enough apart to tell apart (`MINPOSTGRABSIZE`), which is why a short part
/// is moved rather than stretched when clicked near an end, and parts drawn at
/// a fixed size have none.
fn handle_under(sim: &circuit_core::sim::Simulator, elm: usize, gx: i32, gy: i32) -> Option<usize> {
    if !sim.get_elm(elm)?.resizable() {
        return None;
    }
    Editor::handle_at(sim, elm, gx, gy, MIN_POST_GRAB_SIZE)
}

/// The element a press or hover at a circuit coordinate is about.
///
/// As in `CirSim.mouseSelect`, the element already under the pointer keeps the
/// pointer while it is on one of its handles, even outside its bounding box;
/// otherwise the bounding boxes decide. Where no box contains the pointer, the
/// original still picked an element whose post was within reach; the port
/// picks one whose handle is, so a handle that sticks out of its part's box
/// can be grabbed from any side.
fn pick(s: &Session, gx: i32, gy: i32) -> Option<usize> {
    s.editor
        .mouse_elm
        .filter(|&i| handle_under(&s.sim, i, gx, gy).is_some())
        .or_else(|| Editor::hit_test(&s.sim, gx, gy))
        .or_else(|| (0..s.sim.elms.len()).find(|&i| handle_under(&s.sim, i, gx, gy).is_some()))
}

/// Start resizing `elm` by `handle` from a press at `gx, gy` (`press` is the
/// same point snapped to the grid). The handle then follows the pointer's
/// travel since the press in whole grid steps, as `CirSim.dragPost` moved it
/// by snapped offsets, so grabbing it slightly off-centre does not make it
/// jump. Measuring from the press, rather than from the last event as the
/// original did, means a position the part refuses does not leave the handle
/// lagging behind the pointer afterwards.
fn begin_resize(s: &mut Session, elm: usize, handle: usize, gx: i32, gy: i32, press: (i32, i32)) {
    s.editor.begin_drag(&s.sim, Some(elm), gx, gy);
    let b = s.sim.elms[elm].base();
    let start = if handle == 0 {
        (b.x, b.y)
    } else {
        (b.x2, b.y2)
    };
    s.gesture = Gesture::DragHandle {
        elm,
        handle,
        press,
        start,
    };
}

/// True when nothing but `elm` is selected, which is the original's
/// `anySelectedButMouse` test.
fn only_selected(sim: &circuit_core::sim::Simulator, elm: usize) -> bool {
    Editor::selection(sim).iter().all(|&i| i == elm)
}

/// Move a free-standing element's second point, honoring the element's own
/// `drag` rules (the core's port of `CircuitElm.drag` and its overrides).
fn drag_out(s: &mut Session, i: usize, x: f64, y: f64) {
    if i >= s.sim.elms.len() {
        return;
    }
    let (sx, sy) = s.snap_at(x, y);
    let grid = s.sim.st.grid_size;
    s.sim.elms[i].drag(grid, sx, sy);
}

// ---------------------------------------------------------------------------
// Mouse
// ---------------------------------------------------------------------------

pub fn mouse_move(s: &mut Session, x: f64, y: f64) {
    let (gx, gy) = s.view.to_circuit(x, y);
    s.pointer = (gx, gy);
    // What is under the pointer, for highlighting and the info panel. The
    // bounding boxes this uses are the ones the last render computed, so a
    // front-end must render a frame before hovering means anything — the same
    // ordering the original had.
    s.editor.mouse_elm = pick(s, gx, gy);
    s.editor.mouse_handle = s
        .editor
        .mouse_elm
        .and_then(|i| handle_under(&s.sim, i, gx, gy));
    s.editor.mouse_post = Editor::post_at(&s.sim, gx, gy);
}

pub fn mouse_down(s: &mut Session, x: f64, y: f64, mods: u32) {
    let (gx, gy) = s.view.to_circuit(x, y);
    s.pointer = (gx, gy);
    s.drag_screen = (x, y);
    s.drag_moved = false;
    let hit = pick(s, gx, gy);
    s.editor.mouse_elm = hit;
    s.editor.mouse_handle = hit.and_then(|i| handle_under(&s.sim, i, gx, gy));

    // A click on a switch lever flips it, whatever mode we are in. The snapshot
    // is taken first so the flip is one undo step, even though the original
    // (which returned before its `pushUndo`) left it un-undoable. A push
    // switch is held instead, until `mouse_up` lets it spring back.
    if let Some(sw) = Editor::switch_at(&s.sim, gx, gy) {
        s.editor.mouse_post = None;
        s.editor.press_switch(&mut s.sim, sw);
        s.sim.analyze_circuit();
        s.stale = false;
        s.gesture = Gesture::None;
        return;
    }
    // So does a key or a knob on a part that has one there (a keypad, an
    // encoder); it is held until `mouse_up`.
    if s.editor.press_part(&mut s.sim, gx, gy) {
        s.editor.mouse_post = None;
        s.sim.analyze_circuit();
        s.stale = false;
        s.gesture = Gesture::None;
        return;
    }

    // A modifier starts a one-off gesture; otherwise the mode from the toolbar
    // decides. The precedence is the original's.
    let mode = if mods & MOD_ALT != 0 {
        MouseMode::DragAll
    } else if mods & MOD_SHIFT != 0 {
        MouseMode::Select
    } else if mods & MOD_CTRL != 0 {
        MouseMode::DragPost
    } else {
        s.editor.mode
    };
    let (gx_snap, gy_snap) = s.snap_at(x, y);

    if !s.editable {
        s.editor.selected_area = None;
        if mode == MouseMode::DragAll {
            s.gesture = Gesture::Pan;
        } else if let Some(i) = hit {
            if !s.sim.elms[i].is_selected() {
                Editor::clear_selection(&mut s.sim);
                s.sim.elms[i].set_selected(true);
            }
            s.gesture = Gesture::None;
        } else {
            s.gesture = Gesture::Select { origin: (gx, gy) };
        }
        return;
    }

    match mode {
        MouseMode::AddElm => {
            s.editor.begin_drag(&s.sim, None, gx, gy);
            let made = s
                .editor
                .adding
                .clone()
                .and_then(|name| Editor::add_element(&mut s.sim, &name, gx, gy));
            s.gesture = match made {
                Some(i) => Gesture::AddElm(i),
                None => Gesture::None,
            };
        }
        MouseMode::DragAll => {
            // Panning is not a document change, so it takes no undo snapshot.
            s.gesture = Gesture::Pan;
        }
        MouseMode::DragRow => {
            s.gesture = Gesture::DragRow(gy_snap);
        }
        MouseMode::DragColumn => {
            s.gesture = Gesture::DragColumn(gx_snap);
        }
        // The original's drag-post mode takes whichever end of the part under
        // the pointer is nearer, wherever on the part the press lands; a press
        // that never moves it splits a wire instead (see `mouse_up`).
        MouseMode::DragPost => match hit.filter(|&i| s.sim.elms[i].resizable()) {
            Some(elm) => {
                let handle = Editor::nearest_handle(&s.sim, elm, gx, gy);
                begin_resize(s, elm, handle, gx, gy, (gx_snap, gy_snap));
            }
            None => s.gesture = Gesture::None,
        },
        // The DragSelected mode moves the selection wherever the press lands,
        // so an empty-space press is not a rubber band in that mode.
        MouseMode::DragSelected => {
            s.editor.selected_area = None;
            s.editor.begin_drag(&s.sim, hit, gx, gy);
            // Deltas are measured between grid points, so the anchor must be
            // the snapped press position rather than the raw one.
            s.editor.drag_from = Some((gx_snap, gy_snap));
            s.gesture = Gesture::DragSelected;
        }
        // Select, and (defensively) anything else: pick up an element, grab one
        // of its handles, or start a rubber band on empty space.
        _ => {
            s.editor.selected_area = None;
            match hit {
                Some(i) => {
                    // `CirSim.onMouseDown`: a handle resizes only a part with
                    // more than one post, and only when no other part is
                    // selected (that press drags the selection instead).
                    let grabbed = if only_selected(&s.sim, i) && s.sim.elms[i].post_count() > 1 {
                        s.editor.mouse_handle
                    } else {
                        None
                    };
                    match grabbed {
                        Some(handle) => begin_resize(s, i, handle, gx, gy, (gx_snap, gy_snap)),
                        None => {
                            // Dragging a member of a multi-element selection
                            // moves the whole selection, so only a click on an
                            // unselected element replaces the selection.
                            if !s.sim.elms[i].is_selected() {
                                Editor::clear_selection(&mut s.sim);
                                s.sim.elms[i].set_selected(true);
                            }
                            s.editor.begin_drag(&s.sim, Some(i), gx, gy);
                            s.editor.drag_from = Some((gx_snap, gy_snap));
                            s.gesture = Gesture::DragSelected;
                        }
                    }
                }
                None => {
                    s.gesture = Gesture::Select { origin: (gx, gy) };
                }
            }
        }
    }
}

pub fn mouse_drag(s: &mut Session, x: f64, y: f64) {
    let (gx, gy) = s.view.to_circuit(x, y);
    s.pointer = (gx, gy);
    let gesture = s.gesture;
    match gesture {
        Gesture::None => {}
        Gesture::Pan => {
            let (dx, dy) = (x - s.drag_screen.0, y - s.drag_screen.1);
            s.view.pan(dx, dy);
        }
        Gesture::AddElm(i) => drag_out(s, i, x, y),
        Gesture::DragSelected => {
            let target = s.snap_at(x, y);
            if let Some(from) = s.editor.drag_from {
                let (dx, dy) = (target.0 - from.0, target.1 - from.1);
                if dx != 0 || dy != 0 {
                    let anchored = Editor::selection(&s.sim)
                        .first()
                        .map(|&i| (s.sim.elms[i].base().x, s.sim.elms[i].base().y));
                    // `move_selected` refuses a move that would stack elements
                    // on top of each other, and says so only by not moving; the
                    // delta is therefore only consumed when something moved.
                    Editor::move_selected(&mut s.sim, dx, dy);
                    let after = Editor::selection(&s.sim)
                        .first()
                        .map(|&i| (s.sim.elms[i].base().x, s.sim.elms[i].base().y));
                    if after != anchored && after.is_some() {
                        s.editor.drag_from = Some(target);
                        s.drag_moved = true;
                        s.mark_stale();
                    }
                }
            }
        }
        Gesture::DragHandle {
            elm,
            handle,
            press,
            start,
        } => {
            if elm < s.sim.elms.len() {
                let pointer = s.snap_at(x, y);
                let target = (start.0 + pointer.0 - press.0, start.1 + pointer.1 - press.1);
                let ends = |s: &Session| {
                    let b = s.sim.elms[elm].base();
                    (b.x, b.y, b.x2, b.y2)
                };
                let before = ends(s);
                Editor::resize(&mut s.sim, elm, handle, target.0, target.1);
                if ends(s) != before {
                    // A part that actually changed shape was resized; a press
                    // that never changed it is the original's ctrl-click,
                    // which splits a wire instead.
                    s.drag_moved = true;
                    s.mark_stale();
                }
            }
        }
        Gesture::DragRow(row) => {
            let dy = s.snap_at(x, y).1 - row;
            if dy != 0 {
                drag_line(s, true, row, dy);
                s.gesture = Gesture::DragRow(row + dy);
                s.mark_stale();
            }
        }
        Gesture::DragColumn(column) => {
            let dx = s.snap_at(x, y).0 - column;
            if dx != 0 {
                drag_line(s, false, column, dx);
                s.gesture = Gesture::DragColumn(column + dx);
                s.mark_stale();
            }
        }
        Gesture::Select { origin } => {
            let r = rect_between(origin, (gx, gy));
            Editor::select_rect(&mut s.sim, &r);
            s.editor.selected_area = Some(r);
        }
    }
    s.drag_screen = (x, y);
}

/// Move every post sitting on one grid line, as the original's Drag Row and
/// Drag Column modes do.
fn drag_line(s: &mut Session, horizontal: bool, line: i32, delta: i32) {
    for i in 0..s.sim.elms.len() {
        for post in 0..2 {
            let b = s.sim.elms[i].base();
            let (here, ox, oy) = if post == 0 {
                (if horizontal { b.y } else { b.x }, b.x, b.y)
            } else {
                (if horizontal { b.y2 } else { b.x2 }, b.x2, b.y2)
            };
            if here != line {
                continue;
            }
            let (nx, ny) = if horizontal {
                (ox, oy + delta)
            } else {
                (ox + delta, oy)
            };
            Editor::move_point(&mut s.sim, i, post, nx, ny);
        }
    }
}

/// Remove the current selection.
///
/// Called by the session, which takes the undo snapshot first.
pub fn delete_selection(s: &mut Session) {
    Editor::delete_selected(&mut s.sim);
    // Every index the editor was holding may now name a different element.
    s.editor.mouse_elm = None;
    s.editor.mouse_post = None;
    s.editor.mouse_handle = None;
    s.editor.selected_area = None;
    s.editor.drag_elm = None;
    s.editor.drag_from = None;
    s.scroll = None;
    s.mark_stale();
}

pub fn mouse_up(s: &mut Session, x: f64, y: f64) {
    let (gx, gy) = s.view.to_circuit(x, y);
    s.pointer = (gx, gy);
    let gesture = std::mem::replace(&mut s.gesture, Gesture::None);
    // A push switch springs back wherever the pointer lets go.
    let mut changed = s.editor.release_switch(&mut s.sim);
    changed |= s.editor.release_part(&mut s.sim);
    match gesture {
        Gesture::AddElm(i) => {
            Editor::finish_add(&mut s.sim, i, gx, gy);
            s.editor.end_drag(&s.sim);
            changed = true;
        }
        Gesture::DragHandle { .. } => {
            // A press that never moved a post is the original's ctrl-click,
            // which splits a wire instead. A press that did move one is a
            // resize, and must not also split.
            let split = if s.drag_moved {
                false
            } else {
                match Editor::hit_test(&s.sim, gx, gy) {
                    Some(i) => {
                        // Align the split to the wire's axis, as `doSplit` did,
                        // so an off-axis click cannot create a diagonal wire.
                        let b = s.sim.elms[i].base();
                        let at = if b.x == b.x2 { (b.x, gy) } else { (gx, b.y) };
                        Editor::split_wire(&mut s.sim, i, at.0, at.1)
                    }
                    None => false,
                }
            };
            s.editor.end_drag(&s.sim);
            changed = split || s.drag_moved;
        }
        Gesture::DragSelected | Gesture::DragRow(_) | Gesture::DragColumn(_) => {
            s.editor.end_drag(&s.sim);
            changed = true;
        }
        Gesture::Select { .. } => {
            // A click that never dragged anything clears the selection, which
            // is what the original's mouse-up did.
            if s.editor.selected_area.is_none() {
                Editor::clear_selection(&mut s.sim);
            }
            s.editor.selected_area = None;
        }
        Gesture::Pan | Gesture::None => {}
    }
    if changed {
        // One analysis per gesture, after the last change, so the frame the
        // front-end draws next is consistent with the document.
        s.sim.analyze_circuit();
        s.stale = false;
    }
    s.editor.mouse_elm = pick(s, gx, gy);
    s.editor.mouse_handle = s
        .editor
        .mouse_elm
        .and_then(|i| handle_under(&s.sim, i, gx, gy));
}

/// Wheel over a resistor, capacitor or inductor steps its primary value through
/// the E12 ladder, as the original's scroll-value popup did; otherwise the
/// wheel zooms about the pointer.
pub fn wheel(s: &mut Session, delta: f64, x: f64, y: f64) {
    let (gx, gy) = s.view.to_circuit(x, y);
    s.pointer = (gx, gy);
    if s.editable && scroll_value(s, gx, gy, delta) {
        return;
    }
    if !delta.is_finite() || delta == 0.0 {
        return;
    }
    s.view.zoom_at(zoom_factor(delta), x, y);
}

/// One wheel notch is taken to be 100 CSS pixels of `deltaY` — Chrome's
/// default, and the only scale a browser hands us without the `deltaMode`
/// convention — and a notch changes the scale by 20%.
fn zoom_factor(delta: f64) -> f64 {
    1.2f64.powf(-delta / 100.0)
}

fn scroll_value(s: &mut Session, gx: i32, gy: i32, delta: f64) -> bool {
    let Some(elm) = Editor::hit_test(&s.sim, gx, gy) else {
        s.scroll = None;
        return false;
    };
    let Some((minpow, maxpow)) = ScrollTable::for_kind(s.sim.elms[elm].kind()) else {
        s.scroll = None;
        return false;
    };
    // The ladder belongs to the element the gesture started on. Moving to
    // another element (or editing one) starts a fresh one from its value.
    if s.scroll.as_ref().map(|sc| sc.elm) != Some(elm) {
        let Some(ei) = s.sim.elms[elm].edit_info(0) else {
            s.scroll = None;
            return false;
        };
        let table = ScrollTable::new(minpow, maxpow, ei.value, |a, b| {
            circuit_core::units::get_short_unit_text(a, "")
                == circuit_core::units::get_short_unit_text(b, "")
        });
        s.scroll = Some(ScrollSession { elm, table });
    }
    let stepped = match s.scroll.as_mut() {
        Some(sc) => sc.table.step(delta),
        None => return false,
    };
    // A wheel event that did not move a row is still consumed: it belongs to
    // the ladder, not to the zoom.
    let Some(new_value) = stepped else {
        return true;
    };
    let Some(mut ei) = s.sim.elms[elm].edit_info(0) else {
        return true;
    };
    ei.value = new_value;
    let mut st = std::mem::take(&mut s.sim.st);
    s.sim.elms[elm].set_edit_value(0, &ei, &mut st);
    s.sim.st = st;
    s.mark_stale();
    true
}

// ---------------------------------------------------------------------------
// Keyboard
// ---------------------------------------------------------------------------

pub fn key(s: &mut Session, k: &str, mods: u32) -> bool {
    match k {
        "Delete" | "Backspace" => {
            if !s.editable || Editor::selection(&s.sim).is_empty() {
                return false;
            }
            s.delete_selection();
            true
        }
        "Escape" => {
            s.editor.mode = MouseMode::Select;
            s.editor.adding = None;
            s.editor.selected_area = None;
            s.gesture = Gesture::None;
            true
        }
        // The original's Zoom In/Out menu items, which the `+`/`-` keys mirror.
        "+" | "=" => {
            s.zoom_by(0.2);
            true
        }
        "-" | "_" => {
            s.zoom_by(-0.2);
            true
        }
        "0" => {
            s.set_scale(1.0);
            true
        }
        _ => {
            if mods & MOD_CTRL != 0 {
                if !s.editable {
                    return false;
                }
                match k.to_ascii_lowercase().as_str() {
                    "z" => s.undo(),
                    "y" => s.redo(),
                    _ => false,
                }
            } else if s.editable {
                shortcut_key(s, k)
            } else {
                false
            }
        }
    }
}

/// A printable character that is one element's shortcut starts adding it.
fn shortcut_key(s: &mut Session, k: &str) -> bool {
    let mut chars = k.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return false;
    };
    // Printable ASCII only: the original keyed its table by key code and only
    // consulted it between 32 and 127.
    let code = c as u32;
    if code <= 32 || code >= 127 {
        return false;
    }
    match s.shortcuts.get(&c).copied() {
        Some(class) => {
            s.editor.mode = MouseMode::AddElm;
            s.editor.adding = Some(class.to_string());
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::{session, DIVIDER, WITH_SWITCH};
    use circuit_core::draw::ApproxTextMetrics;
    use circuit_core::elm::{is_a, registry, ElmKind};

    fn render(s: &mut Session) {
        let mut m = ApproxTextMetrics;
        s.render(&mut m);
    }

    #[test]
    fn the_shortcut_table_matches_the_core() {
        for &(c, name) in SHORTCUTS {
            let e = registry::construct_element(name, 0, 0)
                .unwrap_or_else(|| panic!("{name} cannot be constructed"));
            assert_eq!(e.shortcut(), c, "{name}");
        }
        // Nothing the registry can build has a shortcut that was left out.
        for name in CONSTRUCTIBLE {
            let Some(e) = registry::construct_element(name, 0, 0) else {
                continue;
            };
            // Several classes inherit the same shortcut (every rail is 'V'),
            // and the original's table kept whichever menu entry was added
            // last; all that matters here is that the character is claimed.
            let c = e.shortcut();
            if c != '\0' {
                assert!(
                    SHORTCUTS.iter().any(|&(sc, _)| sc == c),
                    "{name} has shortcut {c:?} which the table does not list"
                );
            }
        }
    }

    #[test]
    fn a_click_selects_and_a_drag_moves_the_element() {
        let mut s = session(DIVIDER);
        // The upper resistor runs from (48,0) to (48,32) in circuit space.
        let (sx, sy) = s.view.to_screen(48.0, 16.0);
        mouse_down(&mut s, sx, sy, 0);
        let hit = s.mouse_elm();
        assert!(hit >= 0);
        assert!(s.sim.elms[hit as usize].is_selected());
        let before = s.sim.elms[hit as usize].base().y;
        // Drag one grid step down.
        let step = 16.0 * s.view.scale();
        mouse_drag(&mut s, sx, sy + step);
        mouse_up(&mut s, sx, sy + step);
        let after = s.sim.elms[hit as usize].base().y;
        assert_eq!(after - before, 16, "the element should follow the pointer");
        assert!(s.can_undo(), "a drag is one undo step");
        assert!(s.undo());
    }

    #[test]
    fn clicking_a_switch_lever_flips_it() {
        let mut s = session(WITH_SWITCH);
        render(&mut s);
        let sw = (0..s.element_count())
            .find(|&i| is_a(s.sim.elms[i].kind(), ElmKind::Switch))
            .expect("a switch");
        assert!(s.dump().contains("s 32 0 32 32 0 1 false"));
        let p = s.sim.elms[sw].post(0);
        let (sx, sy) = s.view.to_screen(p.x as f64, p.y as f64 + 8.0);
        mouse_down(&mut s, sx, sy, 0);
        mouse_up(&mut s, sx, sy);
        assert!(s.dump().contains("s 32 0 32 32 0 0 false"), "{}", s.dump());
        assert!(s.undo(), "the flip is undoable");
        assert!(s.dump().contains("s 32 0 32 32 0 1 false"));
    }

    #[test]
    fn a_push_switch_is_closed_only_while_the_button_is_down() {
        let mut s = session(&WITH_SWITCH.replace("0 1 false", "0 1 true"));
        render(&mut s);
        let sw = (0..s.element_count())
            .find(|&i| is_a(s.sim.elms[i].kind(), ElmKind::Switch))
            .expect("a switch");
        let p = s.sim.elms[sw].post(0);
        let (sx, sy) = s.view.to_screen(p.x as f64, p.y as f64 + 8.0);

        mouse_down(&mut s, sx, sy, 0);
        assert!(s.dump().contains("s 32 0 32 32 0 0 true"), "{}", s.dump());
        // The pointer may wander off the lever before it lets go; the switch
        // springs back all the same.
        mouse_drag(&mut s, sx + 200.0, sy);
        mouse_up(&mut s, sx + 200.0, sy);
        assert!(s.dump().contains("s 32 0 32 32 0 1 true"), "{}", s.dump());
        assert!(!s.can_undo(), "a press that springs back is not an edit");
    }

    #[test]
    fn a_click_on_a_keypad_key_holds_it_until_the_button_comes_up() {
        let mut s = session(&format!("{DIVIDER}243 200 0 356 112 0\n"));
        render(&mut s);
        let keypad = (0..s.element_count())
            .find(|&i| s.sim.elms[i].kind() == ElmKind::Keypad)
            .expect("a keypad");
        let info = |s: &Session| {
            let mut arr = vec![String::new(); 10];
            s.sim.elms[keypad].get_info(&mut arr);
            arr[1].clone()
        };
        // Key '5': the keys start 40 right of the anchor and 4 above it,
        // 28 apart; aim for the middle of one.
        let (sx, sy) = s
            .view
            .to_screen(200.0 + 40.0 + 28.0 + 12.0, -4.0 + 28.0 + 12.0);
        let before = s.dump();
        mouse_down(&mut s, sx, sy, 0);
        assert_eq!(info(&s), "key 5 held");
        mouse_up(&mut s, sx, sy);
        assert_eq!(info(&s), "no key held");
        assert_eq!(s.dump(), before, "pressing a key moves nothing");
        assert!(!s.can_undo(), "and is not an edit");
    }

    #[test]
    fn a_rubber_band_selects_everything_it_covers() {
        let mut s = session(DIVIDER);
        s.set_mouse_mode("Select");
        // Start well clear of the circuit and drag across it.
        let (x0, y0) = s.view.to_screen(-80.0, -80.0);
        let (x1, y1) = s.view.to_screen(96.0, 96.0);
        mouse_down(&mut s, x0, y0, 0);
        assert_eq!(s.mouse_elm(), -1);
        mouse_drag(&mut s, x1, y1);
        assert_eq!(Editor::selection(&s.sim).len(), s.element_count());
        mouse_up(&mut s, x1, y1);
        assert!(!Editor::selection(&s.sim).is_empty());
    }

    #[test]
    fn a_click_on_empty_space_clears_the_selection() {
        let mut s = session(DIVIDER);
        s.select_all();
        assert_eq!(Editor::selection(&s.sim).len(), 6);
        let (x, y) = s.view.to_screen(-400.0, -400.0);
        mouse_down(&mut s, x, y, 0);
        mouse_up(&mut s, x, y);
        assert!(Editor::selection(&s.sim).is_empty());
    }

    #[test]
    fn alt_drag_pans_without_touching_the_document() {
        let mut s = session(DIVIDER);
        let before = s.dump();
        let t0 = s.view.transform;
        mouse_down(&mut s, 100.0, 100.0, MOD_ALT);
        mouse_drag(&mut s, 140.0, 90.0);
        mouse_up(&mut s, 140.0, 90.0);
        assert_eq!(s.view.transform[4], t0[4] + 40.0);
        assert_eq!(s.view.transform[5], t0[5] - 10.0);
        assert_eq!(s.dump(), before);
        assert!(!s.can_undo(), "panning is not undoable");
    }

    #[test]
    fn ctrl_drag_moves_one_post() {
        let mut s = session(DIVIDER);
        let (sx, sy) = s.view.to_screen(48.0, 32.0);
        // (48,32) is the shared node of the two resistors.
        mouse_down(&mut s, sx, sy, MOD_CTRL);
        let step = 16.0 * s.view.scale();
        mouse_drag(&mut s, sx + step, sy);
        mouse_up(&mut s, sx + step, sy);
        let moved = s.sim.elms.iter().any(|e| {
            (e.base().x, e.base().y) == (64, 32) || (e.base().x2, e.base().y2) == (64, 32)
        });
        assert!(moved, "a post should have landed on (64,32)");
    }

    /// Place `class` by dragging from `from` to `to` (circuit coordinates),
    /// then go back to Select mode with a fresh frame. Returns its index.
    fn placed(s: &mut Session, class: &str, from: (f64, f64), to: (f64, f64)) -> usize {
        assert!(s.start_add(class));
        let (x0, y0) = s.view.to_screen(from.0, from.1);
        let (x1, y1) = s.view.to_screen(to.0, to.1);
        mouse_down(s, x0, y0, 0);
        mouse_drag(s, x1, y1);
        mouse_up(s, x1, y1);
        assert!(s.set_mouse_mode("Select"));
        Editor::clear_selection(&mut s.sim);
        render(s);
        s.element_count() - 1
    }

    fn ends(s: &Session, i: usize) -> (i32, i32, i32, i32) {
        let b = s.sim.elms[i].base();
        (b.x, b.y, b.x2, b.y2)
    }

    /// Move the pointer to a circuit coordinate, then press there.
    fn press_at(s: &mut Session, x: f64, y: f64) {
        let (sx, sy) = s.view.to_screen(x, y);
        mouse_move(s, sx, sy);
        mouse_down(s, sx, sy, 0);
    }

    fn drag_to(s: &mut Session, x: f64, y: f64) {
        let (sx, sy) = s.view.to_screen(x, y);
        mouse_drag(s, sx, sy);
    }

    fn release_at(s: &mut Session, x: f64, y: f64) {
        let (sx, sy) = s.view.to_screen(x, y);
        mouse_up(s, sx, sy);
    }

    #[test]
    fn a_handle_drag_resizes_from_where_it_was_grabbed_and_keeps_a_transistor_straight() {
        let mut s = session(DIVIDER);
        let t = placed(&mut s, "NTransistorElm", (320.0, 320.0), (384.0, 320.0));
        assert_eq!(ends(&s, t), (320, 320, 384, 320));
        // Grabbing the far handle a few units off-centre moves nothing yet:
        // the handle follows the pointer's travel, not its absolute position.
        press_at(&mut s, 386.0, 322.0);
        drag_to(&mut s, 387.0, 321.0);
        assert_eq!(ends(&s, t), (320, 320, 384, 320), "no jump on grab");
        // One grid step right lengthens it by one grid step.
        drag_to(&mut s, 402.0, 325.0);
        assert_eq!(ends(&s, t), (320, 320, 400, 320));
        // Swung mostly downwards it turns vertical instead of skewing, and
        // every pin stays on the grid where a wire can reach it.
        drag_to(&mut s, 338.0, 402.0);
        assert_eq!(ends(&s, t), (320, 320, 320, 400));
        let e = &s.sim.elms[t];
        for p in 0..e.post_count() {
            let q = e.post(p);
            assert!(
                q.x % 16 == 0 && q.y % 16 == 0,
                "pin {p} at {q:?} is off the grid"
            );
        }
        release_at(&mut s, 338.0, 402.0);
        assert!(s.undo());
        assert_eq!(
            ends(&s, t),
            (320, 320, 384, 320),
            "the resize is one undo step"
        );
    }

    #[test]
    fn pressing_a_pin_that_is_not_a_handle_moves_the_whole_part() {
        let mut s = session(DIVIDER);
        let t = placed(&mut s, "NTransistorElm", (320.0, 320.0), (384.0, 320.0));
        // The collector sits 16 above the far handle: grabbing it used to drag
        // the far handle up to the pointer and skew the transistor.
        let c = s.sim.elms[t].post(1);
        assert_eq!((c.x, c.y), (384, 304));
        press_at(&mut s, 384.0, 304.0);
        drag_to(&mut s, 400.0, 304.0);
        release_at(&mut s, 400.0, 304.0);
        assert_eq!(ends(&s, t), (336, 320, 400, 320));
    }

    #[test]
    fn the_part_under_the_pointer_shows_its_handles() {
        let mut s = session(DIVIDER);
        // The upper resistor, `r 48 0 48 32`, away from both ends.
        let (sx, sy) = s.view.to_screen(48.0, 16.0);
        mouse_move(&mut s, sx, sy);
        render(&mut s);
        let ops = s.dl.ops();
        let cyan_squares = [[45.0, -3.0, 7.0, 7.0], [45.0, 29.0, 7.0, 7.0]];
        for sq in cyan_squares {
            assert!(
                ops.windows(5)
                    .any(|w| w[0] == circuit_core::draw::op::FILL_RECT && w[1..] == sq),
                "missing handle {sq:?}"
            );
        }
        // With the pointer on an end, that handle is the grabbed one.
        let (sx, sy) = s.view.to_screen(48.0, 32.0);
        mouse_move(&mut s, sx, sy);
        assert!(s.editor.mouse_handle.is_some());
        // Nothing hovered, nothing drawn.
        mouse_move(&mut s, -1000.0, -1000.0);
        render(&mut s);
        let ops = s.dl.ops();
        assert!(!ops
            .windows(5)
            .any(|w| w[0] == circuit_core::draw::op::FILL_RECT && w[1..] == cyan_squares[0]));
    }

    #[test]
    fn a_chip_has_no_handles_to_resize_by() {
        let mut s = session(DIVIDER);
        let chip = placed(&mut s, "DFlipFlopElm", (320.0, 320.0), (384.0, 320.0));
        assert_eq!(ends(&s, chip), (320, 320, 384, 320));
        // Where the far handle would be: pressing there never resizes.
        press_at(&mut s, 384.0, 320.0);
        assert!(!matches!(s.gesture, Gesture::DragHandle { .. }));
        drag_to(&mut s, 432.0, 352.0);
        release_at(&mut s, 432.0, 352.0);
        let (x, _, x2, _) = ends(&s, chip);
        assert_eq!(
            x2 - x,
            64,
            "the chip was moved or left alone, never stretched"
        );
    }

    #[test]
    fn add_elm_creates_on_press_and_sizes_on_release() {
        let mut s = session(DIVIDER);
        assert!(s.start_add("ResistorElm"));
        let (x0, y0) = s.view.to_screen(300.0, 300.0);
        let (x1, y1) = s.view.to_screen(332.0, 300.0);
        let before = s.element_count();
        mouse_down(&mut s, x0, y0, 0);
        assert_eq!(s.element_count(), before + 1);
        mouse_drag(&mut s, x1, y1);
        mouse_up(&mut s, x1, y1);
        assert_eq!(s.element_count(), before + 1);
        let new = before;
        let b = s.sim.elms[new].base();
        assert_eq!((b.x2 - b.x, b.y2 - b.y), (32, 0));
        assert!(s.can_undo());
    }

    #[test]
    fn a_transformer_awaiting_its_first_drag_draws_nothing() {
        // A transformer's geometry divides by the distance between its two
        // posts, so between the click and the first move it would draw a line
        // out to the circuit origin. The original never painted such a
        // sizeless `dragElm`, and neither may this frame.
        let mut s = session(DIVIDER);
        render(&mut s);
        let before = s.dl.ops().to_vec();
        let n = s.element_count();
        assert!(s.start_add("TransformerElm"));
        let (x0, y0) = s.view.to_screen(300.0, 300.0);
        mouse_down(&mut s, x0, y0, 0);
        assert_eq!(s.element_count(), n + 1, "the part exists from the click");
        render(&mut s);
        assert_eq!(
            s.dl.ops(),
            before.as_slice(),
            "the sizeless pending part adds nothing to the frame",
        );
        // The first drag gives it two distinct endpoints; now it draws.
        let (x1, y1) = s.view.to_screen(364.0, 300.0);
        mouse_drag(&mut s, x1, y1);
        render(&mut s);
        assert!(
            s.dl.ops().len() > before.len(),
            "a dragged-out transformer draws",
        );
        mouse_up(&mut s, x1, y1);
        assert_eq!(s.element_count(), n + 1);
    }

    #[test]
    fn a_transformer_dragged_straight_down_is_refused_as_it_was_in_the_original() {
        // `TransformerElm.drag` collapses a vertical drag to zero size, so
        // releasing there must discard the part instead of saving the
        // `T x y x y+16` line whose flattened primary divides its coil
        // geometry by zero and paints a chain out to (0, 0).
        let mut s = session(DIVIDER);
        render(&mut s);
        let frame_before = s.dl.ops().to_vec();
        let n = s.element_count();
        assert!(s.start_add("TransformerElm"));
        let (x0, y0) = s.view.to_screen(300.0, 300.0);
        mouse_down(&mut s, x0, y0, 0);
        let g = 16.0 * s.view.scale();
        for step in 1..=3 {
            mouse_drag(&mut s, x0, y0 + g * step as f64);
            render(&mut s);
            assert_eq!(
                s.dl.ops(),
                frame_before.as_slice(),
                "a vertical drag may not put anything on the canvas",
            );
        }
        mouse_up(&mut s, x0, y0 + 2.0 * g);
        assert_eq!(s.element_count(), n, "the vertical transformer is refused");
        // A diagonal drag is accepted (the original takes the vertical
        // component as the winding gap), so the gesture still works.
        assert!(s.start_add("TransformerElm"));
        mouse_down(&mut s, x0, y0, 0);
        let (x1, y1) = s.view.to_screen(364.0, 348.0);
        mouse_drag(&mut s, x1, y1);
        mouse_up(&mut s, x1, y1);
        assert_eq!(s.element_count(), n + 1);
    }

    #[test]
    fn a_wheel_over_a_resistor_steps_its_value_and_elsewhere_zooms() {
        let mut s = session(DIVIDER);
        render(&mut s);
        let r = (0..s.element_count())
            .find(|&i| is_a(s.sim.elms[i].kind(), ElmKind::Resistor))
            .expect("a resistor");
        let before = s.sim.elms[r].edit_info(0).unwrap().value;
        let (sx, sy) = s.view.to_screen(48.0, 16.0);
        let scale = s.view.scale();
        wheel(&mut s, 100.0, sx, sy);
        let after = s.sim.elms[r].edit_info(0).unwrap().value;
        assert!(after > before, "{before} -> {after}");
        assert_eq!(s.view.scale(), scale, "a value gesture must not zoom");
        // Away from any part the wheel zooms about the pointer.
        let (ex, ey) = s.view.to_screen(-200.0, -200.0);
        wheel(&mut s, 100.0, ex, ey);
        assert!(s.view.scale() < scale, "scrolling down zooms out");
    }

    #[test]
    fn keys_zoom_undo_and_start_adding() {
        let mut s = session(DIVIDER);
        let scale = s.view.scale();
        assert!(key(&mut s, "+", 0));
        assert!(s.view.scale() > scale);
        assert!(key(&mut s, "-", 0));
        assert!((s.view.scale() - scale).abs() < 1e-9);
        assert!(key(&mut s, "0", 0));
        assert!((s.view.scale() - 1.0).abs() < 1e-9);

        s.select_all();
        assert!(key(&mut s, "Delete", 0));
        assert_eq!(s.element_count(), 0);
        assert!(key(&mut s, "z", MOD_CTRL));
        assert_eq!(s.element_count(), 6);
        assert!(key(&mut s, "y", MOD_CTRL));
        assert_eq!(s.element_count(), 0);

        assert!(key(&mut s, "r", 0));
        assert_eq!(s.mouse_mode(), "AddElm");
        assert!(s.editor.adding.is_some());
        assert!(key(&mut s, "Escape", 0));
        assert_eq!(s.mouse_mode(), "Select");
        assert!(s.editor.adding.is_none());
        // Unclaimed keys are reported as such.
        assert!(!key(&mut s, "F5", 0));
        assert!(!key(&mut s, "q", 0));
        assert!(!key(&mut s, "Delete", 0), "nothing is selected");
    }

    #[test]
    fn the_iteration_budget_scales_with_time_and_speed() {
        // 1 s of wall clock at the default speed (10.2 iterations/timestep).
        assert_eq!(crate::session::iteration_budget(1000.0, 10.2), 1632);
        assert_eq!(crate::session::iteration_budget(16.7, 10.2), 27);
        // Degenerate inputs still make progress, and the top is clamped.
        assert_eq!(crate::session::iteration_budget(0.0, 10.0), 1);
        assert_eq!(crate::session::iteration_budget(-5.0, 10.0), 1);
        assert_eq!(crate::session::iteration_budget(f64::NAN, 10.0), 1);
        assert_eq!(crate::session::iteration_budget(1e9, 10.0), 2_000_000);
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! Analog building blocks: op-amps, controlled sources, analog switches, the
//! composite (subcircuit) element base and the composites built on it — which
//! is where `CrystalElm` lives, next to the `CompositeElm` helpers it needs.
//! Port of the corresponding CircuitJS1 classes (Copyright (C) Paul Falstad and
//! Iain Sharp).
//!
//! Owned by the analog workstream. The dispatch functions below are called
//! first by [`crate::elm::registry`], so this file is the only place that needs
//! to know about the type codes listed here.
//!
//! **Dispatch contract:** `create_ce` may only consume tokens from `toks` once
//! it has decided the type code is its own. Returning `None` after consuming
//! tokens would desynchronise the parser for every later line.
//!
//! ## Composite elements
//!
//! `CompositeElm` is a subcircuit: a small netlist stored inside the element
//! that the solver expands in place. Its local nodes are numbered *within* the
//! element (posts first, then internal nodes) and the links recorded in
//! [`CompNode`] push the global node numbers down into the children, so from the
//! solver's point of view a composite is an ordinary element with
//! `num_posts + num_internal` nodes and a handful of extra voltage sources.
//!
//! Two adaptations are worth knowing about:
//!
//! * **Node order is insertion order.** The original flattened its
//!   `HashMap<Integer, CircuitNode>` by iterating the hash, which made the
//!   internal node numbering depend on the hash order. Node numbering feeds the
//!   matrix row order, so the port uses an insertion-ordered table and gets a
//!   reproducible numbering. External nodes still come first, in the order the
//!   model declares them, exactly as before.
//! * **Children are addressed through the edit contract.** Java casts children
//!   (`(RailElm) compElmList.get(0)`) to poke a field after loading. `dyn Elm`
//!   cannot be downcast here, so those few places go through
//!   [`Elm::edit_info`] / [`Elm::set_edit_value`] — the same accessors the
//!   generated edit dialog uses — or, where the parameter is not editable,
//!   through the save format itself. Every such site says so in a comment.
//!
//! ## Divergences from the original, and why
//!
//! Everything else is a faithful transcription, including behaviours that look
//! wrong (`VCVSElm`'s un-reparsed default expression, `SchmittElm`'s inverted
//! output branches, `VCVSElm.doStep`'s convergence test). These are the places
//! the port deliberately does something else:
//!
//! 1. **Deterministic node numbering** — see above. The original's hash order
//!    only ever affected which internal node got which number.
//! 2. **A composite whose children were not saved keeps them.** The original
//!    consumed one token per child and threw when the line ran out; here the
//!    child built from the model string stands, so a truncated line still
//!    loads.
//! 4. **A missing internal node does not abort the element.** The original
//!    threw `IllegalArgumentException` when an external node was absent from
//!    the model; [`CompositeElm::assemble`] leaves an empty node instead.
//! 5. **Drag-time auto-sizing is not reproduced.** `OpAmpElm`, `ChipElm` and
//!    friends grew while the user dragged them past a threshold; `set_points`
//!    has no drag context here, so the configured size stands. Nothing about
//!    the solution depends on it.
//! 6. **Centred text uses the display list's alignment state.** The original
//!    called a canvas helper; `draw_centered_text` sets the text-align flag
//!    around the draw call, which is the same instruction a renderer needs.
//! 7. **`InvertingSchmittElm`'s pending-threshold fields are not kept.** The
//!    original remembered the last two `getEditInfo` values in scratch fields
//!    its setter then reordered; the port reads them from the current
//!    thresholds, which is identical whenever the dialog is rebuilt between
//!    edits (it is).

use std::collections::HashMap;

use crate::draw::{DisplayList, DrawCtx};
use crate::elm::passive::{CapacitorElm, ResistorElm};
use crate::elm::semiconductor::TransistorElm;
use crate::elm::sources::CurrentElm;
use crate::elm::{
    collect_sibling_voltage_sources, draw_open_polygon, draw_thick_circle, draw_thick_line,
    draw_thick_polygon, Base, EditInfo, Elm, ElmKind, NodeRef, SiblingVoltageSource,
};
use crate::expr::{Expr, ExprState};
use crate::geom::{interp_point, interp_point2, interp_point_offset, Point, Polygon};
use crate::models::{escape, unescape, CustomCompositeModel, ModelStore};
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

/// Type codes owned by this module, for diagnostics and tests.
pub const OWNED_TYPES: &[i32] = &[
    'a' as i32, // OpAmpElm / OpAmpSwapElm
    159,        // AnalogSwitchElm
    160,        // AnalogSwitch2Elm
    179,        // CC2Elm / CC2NegElm
    180,        // TriStateElm
    182,        // SchmittElm
    183,        // InvertingSchmittElm
    212,        // VCVSElm
    213,        // VCCSElm
    214,        // CCVSElm
    215,        // CCCSElm
    400,        // DarlingtonElm
    401,        // ComparatorElm
    402,        // OTAElm
    407,        // OptocouplerElm
    409,        // OpAmpRealElm
    410,        // CustomCompositeElm
    412,        // CrystalElm
];

/// Class names owned by this module.
pub const OWNED_CLASSES: &[&str] = &[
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
    "CrystalElm",
];

/// `CirSim.createCe` arms for analog elements.
#[allow(clippy::too_many_arguments)] // mirrors the original's argument list
pub fn create_ce(
    tint: i32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    f: i32,
    toks: &mut Tokens,
    models: &mut ModelStore,
    grid_size: i32,
) -> Option<Box<dyn Elm>> {
    let e: Box<dyn Elm> = match tint {
        x if x == 'a' as i32 => Box::new(OpAmpElm::undump(x1, y1, x2, y2, f, toks)),
        159 => Box::new(AnalogSwitchElm::undump(x1, y1, x2, y2, f, toks)),
        160 => Box::new(AnalogSwitch2Elm::undump(x1, y1, x2, y2, f, toks)),
        179 => Box::new(Cc2Elm::undump(x1, y1, x2, y2, f, toks)),
        180 => Box::new(TriStateElm::undump(x1, y1, x2, y2, f, toks)),
        182 => Box::new(SchmittElm::undump(x1, y1, x2, y2, f, toks)),
        183 => Box::new(InvertingSchmittElm::undump(x1, y1, x2, y2, f, toks)),
        212 => Box::new(VcvsElm::undump(x1, y1, x2, y2, f, toks)),
        213 => Box::new(VccsElm::undump(x1, y1, x2, y2, f, toks)),
        214 => Box::new(CcvsElm::undump(x1, y1, x2, y2, f, toks)),
        215 => Box::new(CccsElm::undump(x1, y1, x2, y2, f, toks)),
        400 => Box::new(DarlingtonElm::undump(
            x1, y1, x2, y2, f, toks, models, grid_size,
        )),
        401 => Box::new(ComparatorElm::undump(
            x1, y1, x2, y2, f, toks, models, grid_size,
        )),
        402 => Box::new(OtaElm::undump(x1, y1, x2, y2, f, toks, models, grid_size)),
        407 => Box::new(OptocouplerElm::undump(x1, y1, x2, y2, f, models)),
        409 => Box::new(OpAmpRealElm::undump(
            x1, y1, x2, y2, f, toks, models, grid_size,
        )),
        410 => Box::new(CustomCompositeElm::undump(
            x1, y1, x2, y2, f, toks, models, grid_size,
        )),
        412 => Box::new(CrystalElm::undump(
            x1, y1, x2, y2, f, toks, models, grid_size,
        )),
        _ => return None,
    };
    Some(e)
}

/// `CirSim.constructElement` arms for analog elements.
pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    let e: Box<dyn Elm> = match name {
        "OpAmpElm" => Box::new(OpAmpElm::new(x1, y1, false, 16)),
        "OpAmpSwapElm" => Box::new(OpAmpSwapElm::new(x1, y1)),
        "AnalogSwitchElm" => Box::new(AnalogSwitchElm::new(x1, y1)),
        "AnalogSwitch2Elm" => Box::new(AnalogSwitch2Elm::new(x1, y1)),
        "CC2Elm" => Box::new(Cc2Elm::new(x1, y1, 1.0)),
        "CC2NegElm" => Box::new(Cc2NegElm::new(x1, y1)),
        "TriStateElm" => Box::new(TriStateElm::new(x1, y1)),
        "SchmittElm" => Box::new(SchmittElm::new(x1, y1)),
        "InvertingSchmittElm" => Box::new(InvertingSchmittElm::new(x1, y1)),
        "VCVSElm" => Box::new(VcvsElm::new(x1, y1)),
        "VCCSElm" => Box::new(VccsElm::new(x1, y1)),
        "CCVSElm" => Box::new(CcvsElm::new(x1, y1)),
        "CCCSElm" => Box::new(CccsElm::new(x1, y1)),
        "DarlingtonElm" | "NPNDarlingtonElm" => {
            Box::new(DarlingtonElm::new(x1, y1, false, models, 16))
        }
        "PNPDarlingtonElm" => Box::new(DarlingtonElm::new(x1, y1, true, models, 16)),
        "ComparatorElm" => Box::new(ComparatorElm::new(x1, y1, models, 16)),
        "OTAElm" => Box::new(OtaElm::new(x1, y1, models, 16)),
        "OptocouplerElm" => Box::new(OptocouplerElm::new(x1, y1, models)),
        "OpAmpRealElm" => Box::new(OpAmpRealElm::new(x1, y1, models, 16)),
        "CustomCompositeElm" => Box::new(CustomCompositeElm::new(x1, y1, models, 16)),
        "CrystalElm" => Box::new(CrystalElm::new(x1, y1, models, 16)),
        _ => return None,
    };
    Some(e)
}

/// Does this module build `tint`?
pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

/// Kind for a type code this module owns.
pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    Some(match tint {
        x if x == 'a' as i32 => ElmKind::OpAmp,
        159 => ElmKind::AnalogSwitchElm,
        160 => ElmKind::AnalogSwitchElm,
        179 => ElmKind::Cc2,
        180 => ElmKind::TriState,
        182 => ElmKind::Schmitt,
        183 => ElmKind::InvertingSchmitt,
        212 => ElmKind::Vcvs,
        213 => ElmKind::Vccs,
        214 => ElmKind::Ccvs,
        215 => ElmKind::Cccs,
        400 => ElmKind::DarlingtonElm,
        401 => ElmKind::Comparator,
        402 => ElmKind::Ota,
        407 => ElmKind::Optocoupler,
        409 => ElmKind::OpAmpReal,
        410 => ElmKind::CustomComposite,
        412 => ElmKind::Crystal,
        _ => return None,
    })
}

// ===========================================================================
// Composite (subcircuit) base
// ===========================================================================

/// `CompositeElm.FLAG_ESCAPE`.
///
/// Set once a composite has been through [`CompositeElm::load_composite`], and
/// what tells a later load whether the children are separated by escaped spaces
/// or by the `_` of the pre-escape file format.
pub const COMP_FLAG_ESCAPE: i32 = 1;

/// `CircuitNodeLink`: one child post bound to a local node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompNodeLink {
    /// Post (or internal node) index within the child.
    pub num: usize,
    /// Index into `CompositeElm::comp_elm_list`.
    pub elm: usize,
}

/// `CircuitNode`: every child post that shares one local node.
#[derive(Clone, Debug, Default)]
pub struct CompNode {
    pub links: Vec<CompNodeLink>,
}

/// `VoltageSourceRecord`.
#[derive(Clone, Copy, Debug)]
pub struct VoltageSourceRecord {
    pub elm: usize,
    pub vs_num_for_element: usize,
    /// Global voltage-source number, filled in by [`Elm::set_voltage_source`].
    pub vs_node: i32,
}

/// `CompositeElm` — the shared half of every subcircuit.
///
/// Concrete composites own one of these plus whatever display state they need;
/// the [`impl_composite!`] macro forwards the [`Elm`] methods that the base
/// implements to the field.
pub struct CompositeElm {
    pub base: Base,
    /// The children, in model order.
    pub comp_elm_list: Vec<Box<dyn Elm>>,
    /// Local node table: posts first, then the children's internal nodes.
    pub comp_node_list: Vec<CompNode>,
    pub num_posts: usize,
    pub num_nodes: usize,
    /// Connection points, in local node order. Filled in by each subclass's
    /// `set_points`.
    pub posts: Vec<Point>,
    pub voltage_sources: Vec<VoltageSourceRecord>,
}

impl CompositeElm {
    /// `CompositeElm(int xx, int yy)` — the dragging-a-new-element form.
    pub fn new(x: i32, y: i32) -> Self {
        CompositeElm {
            base: Base::at(x, y),
            comp_elm_list: Vec::new(),
            comp_node_list: Vec::new(),
            num_posts: 0,
            num_nodes: 0,
            posts: Vec::new(),
            voltage_sources: Vec::new(),
        }
    }

    /// `CompositeElm(int xa, ..., int f)` — the undump form.
    pub fn from_dump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32) -> Self {
        CompositeElm {
            base: Base::at_points(x1, y1, x2, y2, f),
            comp_elm_list: Vec::new(),
            comp_node_list: Vec::new(),
            num_posts: 0,
            num_nodes: 0,
            posts: Vec::new(),
            voltage_sources: Vec::new(),
        }
    }

    /// `loadComposite(stIn, model, externalNodes)`.
    ///
    /// `model` is the newline- (`\r`-) separated netlist; `external_nodes` lists
    /// the local node numbers that become this element's posts, in post order.
    ///
    /// When `st_in` is present the children's parameters are read from the
    /// element's own saved text rather than from the model's defaults. The
    /// escaping convention depends on [`COMP_FLAG_ESCAPE`], which is what the
    /// original's `useEscape()` tested.
    pub fn load_composite(
        &mut self,
        mut st_in: Option<&mut Tokens>,
        model: &str,
        external_nodes: &[i32],
        models: &mut ModelStore,
        grid_size: i32,
    ) {
        let use_escape = self.base.flags & COMP_FLAG_ESCAPE != 0;
        let mut children: Vec<(Box<dyn Elm>, Vec<i32>)> = Vec::new();

        for line in model.split('\r') {
            let mut st_model = Tokens::new(line);
            if !st_model.has_more() {
                continue;
            }
            let Some(ce_type) = st_model.next() else {
                continue;
            };
            let Some(mut newce) = crate::elm::registry::construct_element(&ce_type, 0, 0) else {
                // The original threw a NullPointerException on an unknown class
                // name; skipping the line loses one child but keeps the rest of
                // the circuit loadable.
                continue;
            };
            if let Some(t) = st_in.as_deref_mut() {
                let tint = newce.dump_type();
                // A composite whose children were not saved (a hand-written or
                // truncated line) keeps the child built from the model string.
                // The original consumed the token unconditionally and threw.
                if let Some(dumped) = t.next() {
                    let dumped = if use_escape {
                        unescape(&dumped)
                    } else {
                        dumped
                    };
                    let mut st_ce =
                        Tokens::with_delims(&dumped, if use_escape { " " } else { "_" });
                    let flags = st_ce.next_i32().unwrap_or(0);
                    if let Some(e) = crate::elm::registry::create_ce(
                        tint, 0, 0, 0, 0, flags, &mut st_ce, models, grid_size,
                    ) {
                        newce = e;
                    }
                }
            }
            // The lib uses `getPostCount` here; oversized model lines leave the
            // child's later posts unbound, which is what the original does too.
            let mut nodes = Vec::new();
            while let Some(tok) = st_model.next() {
                nodes.push(tok.parse::<i32>().unwrap_or(0));
            }
            // `allocNodes` in the original constructor. Note that the original
            // never calls `setPoints` on a child, so the port leaves the child's
            // geometry at its construction defaults as well.
            newce.alloc_nodes();
            children.push((newce, nodes));
        }
        self.assemble(children, external_nodes);
    }

    /// Build the node table from a list of `(child, node of each post)`.
    ///
    /// Shared by [`CompositeElm::load_composite`] and the composites whose
    /// children are built directly so that per-child parameters can be set
    /// without a downcast.
    pub fn assemble(&mut self, children: Vec<(Box<dyn Elm>, Vec<i32>)>, external_nodes: &[i32]) {
        self.comp_elm_list.clear();
        self.comp_node_list.clear();
        self.voltage_sources.clear();

        // Insertion-ordered node table. The original used a `HashMap` and
        // iterated it, which made the internal node numbering depend on the hash
        // order; numbering feeds the matrix row order, so it has to be stable.
        let mut order: Vec<Option<(i32, CompNode)>> = Vec::new();
        let mut hash: HashMap<i32, usize> = HashMap::new();
        let mut scratch = State::default();

        for (ei, (mut child, nodes)) in children.into_iter().enumerate() {
            // Children handed to `assemble` directly (the ones the composites
            // build themselves so they can set a parameter) have not been
            // through `create_ce`, which is what normally allocates them.
            child.alloc_nodes();
            for (this_post, &node_of) in nodes.iter().enumerate() {
                if node_of == 0 {
                    child.set_node(this_post, 0);
                    child.set_node_voltage(this_post, 0.0, &mut scratch);
                    continue;
                }
                let idx = match hash.get(&node_of) {
                    Some(&i) => i,
                    None => {
                        order.push(Some((node_of, CompNode::default())));
                        hash.insert(node_of, order.len() - 1);
                        order.len() - 1
                    }
                };
                if let Some((_, cn)) = order[idx].as_mut() {
                    cn.links.push(CompNodeLink {
                        num: this_post,
                        elm: ei,
                    });
                }
            }
            self.comp_elm_list.push(child);
        }

        // External nodes first, in the order the model declares them. The
        // original threw `IllegalArgumentException` for a node the model never
        // mentions; an empty node keeps the post count and the numbering intact
        // instead of losing the whole element.
        self.num_posts = external_nodes.len();
        for &en in external_nodes {
            let taken = hash.get(&en).copied().and_then(|i| order[i].take());
            self.comp_node_list
                .push(taken.map(|(_, cn)| cn).unwrap_or_default());
        }
        for slot in order.iter_mut() {
            if let Some((_, cn)) = slot.take() {
                self.comp_node_list.push(cn);
            }
        }

        // Then one local node per child internal node.
        for ei in 0..self.comp_elm_list.len() {
            let inodes = self.comp_elm_list[ei].internal_node_count();
            let posts = self.comp_elm_list[ei].post_count();
            for j in 0..inodes {
                self.comp_node_list.push(CompNode {
                    links: vec![CompNodeLink {
                        num: j + posts,
                        elm: ei,
                    }],
                });
            }
        }
        self.num_nodes = self.comp_node_list.len();
        self.posts = vec![Point::new(0, 0); self.num_posts];

        // Enumerate every child voltage source, in model order.
        for ei in 0..self.comp_elm_list.len() {
            let cnt = self.comp_elm_list[ei].voltage_source_count();
            for j in 0..cnt {
                self.voltage_sources.push(VoltageSourceRecord {
                    elm: ei,
                    vs_num_for_element: j,
                    vs_node: 0,
                });
            }
        }

        self.base.flags |= COMP_FLAG_ESCAPE;
    }

    pub fn post_count(&self) -> usize {
        self.num_posts
    }

    pub fn internal_node_count(&self) -> usize {
        self.num_nodes.saturating_sub(self.num_posts)
    }

    pub fn post(&self, n: usize) -> Point {
        self.posts.get(n).copied().unwrap_or(Point::new(0, 0))
    }

    pub fn set_post(&mut self, n: usize, p: Point) {
        if n < self.posts.len() {
            self.posts[n] = p;
        }
    }

    pub fn voltage_source_count(&self) -> usize {
        self.voltage_sources.len()
    }

    /// `setVoltageSource(n, v)` — hand the global source number to the child
    /// that owns it.
    pub fn set_voltage_source(&mut self, n: usize, v: i32) {
        let Some(r) = self.voltage_sources.get(n).copied() else {
            return;
        };
        if let Some(e) = self.comp_elm_list.get_mut(r.elm) {
            e.set_voltage_source(r.vs_num_for_element, v);
        }
        self.voltage_sources[n].vs_node = v;
    }

    /// `setCurrent(vsn, c)`.
    pub fn set_current(&mut self, vsn: i32, c: f64) {
        for i in 0..self.voltage_sources.len() {
            if self.voltage_sources[i].vs_node == vsn {
                let r = self.voltage_sources[i];
                if let Some(e) = self.comp_elm_list.get_mut(r.elm) {
                    e.set_current(vsn, c);
                }
            }
        }
    }

    pub fn power(&self) -> f64 {
        self.comp_elm_list.iter().map(|e| e.get_power()).sum()
    }

    pub fn reset(&mut self) {
        for e in self.comp_elm_list.iter_mut() {
            e.reset();
        }
    }

    pub fn stamp(&mut self, st: &mut State) {
        let siblings = collect_sibling_voltage_sources(&self.comp_elm_list);
        for e in self.comp_elm_list.iter_mut() {
            e.set_parent_list(&siblings);
        }
        for e in self.comp_elm_list.iter_mut() {
            e.stamp(st);
        }
    }

    pub fn start_iteration(&mut self, st: &mut State) {
        for e in self.comp_elm_list.iter_mut() {
            e.start_iteration(st);
        }
    }

    pub fn do_step(&mut self, st: &mut State) {
        for e in self.comp_elm_list.iter_mut() {
            e.do_step(st);
        }
    }

    pub fn step_finished(&mut self, st: &mut State) {
        for e in self.comp_elm_list.iter_mut() {
            e.step_finished(st);
        }
    }

    /// `setNode(p, n)` — push a global node number into every child that binds
    /// this local node.
    pub fn set_node(&mut self, p: usize, n: NodeRef) {
        if p >= self.comp_node_list.len() || p >= self.base.nodes.len() {
            return;
        }
        self.base.nodes[p] = n;
        for i in 0..self.comp_node_list[p].links.len() {
            let l = self.comp_node_list[p].links[i];
            if let Some(c) = self.comp_elm_list.get_mut(l.elm) {
                c.set_node(l.num, n);
            }
        }
    }

    /// `setNodeVoltage(n, c)`. The original's `super.setNodeVoltage` also ran
    /// `calculateCurrent()`, which `CompositeElm` leaves empty, so only the
    /// assignment and the propagation matter.
    pub fn set_node_voltage(&mut self, n: usize, c: f64, st: &mut State) {
        if n >= self.comp_node_list.len() {
            return;
        }
        if n < self.base.volts.len() {
            self.base.volts[n] = c;
        }
        for i in 0..self.comp_node_list[n].links.len() {
            let l = self.comp_node_list[n].links[i];
            if let Some(ce) = self.comp_elm_list.get_mut(l.elm) {
                ce.set_node_voltage(l.num, c, st);
            }
        }
    }

    /// `getCurrentIntoNode(n)`.
    pub fn current_into_node(&self, n: usize) -> f64 {
        let mut c = 0.0;
        if let Some(cn) = self.comp_node_list.get(n) {
            for l in &cn.links {
                if let Some(e) = self.comp_elm_list.get(l.elm) {
                    c += e.get_current_into_node(l.num);
                }
            }
        }
        c
    }

    /// `getConnection(n1, n2)` — are two local nodes joined inside the model?
    ///
    /// Breadth-first over the child elements. A child node that turns out to be
    /// ground counts as connected to everything.
    pub fn get_connection(&self, n1: usize, n2: usize) -> bool {
        let mut connected: Vec<usize> = vec![n1];
        let mut i = 0usize;
        while i < connected.len() {
            let n = connected[i];
            i += 1;
            if n == n2 {
                return true;
            }
            let links = match self.comp_node_list.get(n) {
                Some(cn) => cn.links.clone(),
                None => continue,
            };
            for link in links {
                let Some(lelm) = self.comp_elm_list.get(link.elm) else {
                    continue;
                };
                for k in 0..lelm.connection_node_count() {
                    if k == link.num || !lelm.connection(link.num, k) {
                        continue;
                    }
                    let kn = lelm.connection_node(k);
                    if kn == 0 {
                        return true;
                    }
                    for (m, node) in self.base.nodes.iter().enumerate() {
                        if *node == kn && !connected.contains(&m) {
                            connected.push(m);
                        }
                    }
                }
            }
        }
        false
    }

    /// `hasGroundConnection(n1)` — is a local node tied to ground inside the
    /// model?
    pub fn has_ground_connection(&self, n1: usize) -> bool {
        let mut connected: Vec<usize> = vec![n1];
        let mut i = 0usize;
        while i < connected.len() {
            let n = connected[i];
            i += 1;
            let links = match self.comp_node_list.get(n) {
                Some(cn) => cn.links.clone(),
                None => continue,
            };
            for link in links {
                let Some(lelm) = self.comp_elm_list.get(link.elm) else {
                    continue;
                };
                if lelm.has_ground_connection(link.num) {
                    return true;
                }
                for k in 0..lelm.connection_node_count() {
                    if k == link.num || !lelm.connection(link.num, k) {
                        continue;
                    }
                    let kn = lelm.connection_node(k);
                    for (m, node) in self.base.nodes.iter().enumerate() {
                        if *node == kn && !connected.contains(&m) {
                            connected.push(m);
                        }
                    }
                }
            }
        }
        false
    }

    /// `dumpElements()` — the children's parameter text, one escaped token each.
    pub fn dump_elements(&self) -> String {
        let mut s = String::new();
        for e in &self.comp_elm_list {
            s.push(' ');
            s.push_str(&escape(&strip_internal_coords(&e.dump())));
        }
        s
    }

    /// `dumpElements(mask)`.
    pub fn dump_elements_masked(&self, mask: u32) -> String {
        let mut s = String::new();
        for (i, e) in self.comp_elm_list.iter().enumerate() {
            if mask & (1u32 << i) == 0 {
                continue;
            }
            s.push(' ');
            s.push_str(&escape(&strip_internal_coords(&e.dump())));
        }
        s
    }

    /// Does `child` exist at `i`? Used by the composites that poke at named
    /// children by index.
    pub fn child_count(&self) -> usize {
        self.comp_elm_list.len()
    }
}

/// `dump().replaceFirst("[A-Za-z0-9]+ 0 0 0 0 ", "")`.
///
/// The children are always created at (0, 0), so the coordinate fields are
/// dropped from the saved text. The regex is matched by hand: the leftmost
/// alphanumeric run followed by the four zero coordinates and a space wins. The
/// run is greedy, but a shorter run can never help because the character after
/// it would still have to be a space.
fn strip_internal_coords(s: &str) -> String {
    const TAIL: &str = " 0 0 0 0 ";
    let b: Vec<char> = s.chars().collect();
    let tail: Vec<char> = TAIL.chars().collect();
    let n = b.len();
    let mut i = 0usize;
    while i < n {
        if !b[i].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && b[j].is_ascii_alphanumeric() {
            j += 1;
        }
        if j + tail.len() <= n && b[j..j + tail.len()] == tail[..] {
            let mut out = String::new();
            out.extend(b[..i].iter());
            out.extend(b[j + tail.len()..].iter());
            return out;
        }
        i += 1;
    }
    s.to_string()
}

/// `CircuitElm.drawCenteredText(g, s, x, y, true)`.
fn draw_centered_text(d: &mut DisplayList, s: &str, x: i32, y: i32) {
    d.set_text_align_center();
    d.draw_string(s, x, y);
    d.set_text_align_start();
}

/// Read a child's numeric parameter through the edit contract.
///
/// Java downcast the child and read a field; `dyn Elm` cannot be downcast here,
/// so the value comes back through the same accessor the edit dialog uses. The
/// index is the one the element's own dialog documents.
fn child_param(e: &dyn Elm, idx: usize) -> Option<f64> {
    e.edit_info(idx).map(|ei| ei.value)
}

/// Write a child's numeric parameter through the edit contract.
fn set_child_param(e: &mut dyn Elm, idx: usize, v: f64) {
    let ei = EditInfo::text("", v);
    let mut st = State::default();
    e.set_edit_value(idx, &ei, &mut st);
}

/// Write a child's text parameter (`VCCSElm`'s output expression).
fn set_child_text_param(e: &mut dyn Elm, idx: usize, text: &str) {
    let mut ei = EditInfo::text("", 0.0);
    ei.text = Some(text.to_string());
    let mut st = State::default();
    e.set_edit_value(idx, &ei, &mut st);
}

/// Extra per-element reset work.
///
/// `CompositeElm.reset()` resets the children; several composites also keep
/// their own dot-animation counters, which the original zeroed in an override.
/// The macro below cannot carry a per-element body for one method, so the
/// counters move here.
trait CompositeExtras {
    fn post_reset(&mut self) {}

    /// `CompositeElm.canViewInScope()` is false, and one composite
    /// (`CrystalElm`) turns it back on. `impl_composite!` already writes that
    /// method, so the exception arrives through this hook.
    fn can_view_in_scope_override(&self) -> bool {
        false
    }
}

/// The shared boilerplate of every concrete composite.
///
/// The forwarding methods all reduce to "hand it to `self.comp`"; the extra
/// items are the ones each element answers for itself.
macro_rules! impl_composite {
    ($t:ty, $kind:expr, $dump:expr, $shortcut:expr, { $($extra:tt)* }) => {
        impl Elm for $t {
            fn base(&self) -> &Base {
                &self.comp.base
            }
            fn base_mut(&mut self) -> &mut Base {
                &mut self.comp.base
            }
            fn kind(&self) -> ElmKind {
                $kind
            }
            fn dump_type(&self) -> i32 {
                $dump
            }
            fn non_linear(&self) -> bool {
                // Any useful composite is treated as non-linear, as in the
                // original, so the solver re-iterates through its children.
                true
            }
            fn post_count(&self) -> usize {
                self.comp.post_count()
            }
            fn internal_node_count(&self) -> usize {
                self.comp.internal_node_count()
            }
            fn post(&self, n: usize) -> Point {
                self.comp.post(n)
            }
            fn voltage_source_count(&self) -> usize {
                self.comp.voltage_source_count()
            }
            fn set_voltage_source(&mut self, n: usize, v: i32) {
                self.comp.set_voltage_source(n, v);
            }
            fn set_current(&mut self, vn: i32, c: f64) {
                self.comp.set_current(vn, c);
            }
            fn set_node(&mut self, p: usize, n: NodeRef) {
                self.comp.set_node(p, n);
            }
            fn set_node_voltage(&mut self, n: usize, v: f64, st: &mut State) {
                self.comp.set_node_voltage(n, v, st);
            }
            fn get_current_into_node(&self, n: usize) -> f64 {
                self.comp.current_into_node(n)
            }
            fn has_ground_connection(&self, n1: usize) -> bool {
                self.comp.has_ground_connection(n1)
            }
            fn get_power(&self) -> f64 {
                self.comp.power()
            }
            fn can_view_in_scope(&self) -> bool {
                self.can_view_in_scope_override()
            }
            fn reset(&mut self) {
                self.comp.reset();
                self.post_reset();
            }
            fn stamp(&mut self, st: &mut State) {
                self.comp.stamp(st);
            }
            fn start_iteration(&mut self, st: &mut State) {
                self.comp.start_iteration(st);
            }
            fn do_step(&mut self, st: &mut State) {
                self.comp.do_step(st);
            }
            fn step_finished(&mut self, st: &mut State) {
                self.comp.step_finished(st);
            }
            fn children(&self) -> Option<&[Box<dyn Elm>]> {
                Some(&self.comp.comp_elm_list)
            }
            fn children_mut(&mut self) -> Option<&mut Vec<Box<dyn Elm>>> {
                Some(&mut self.comp.comp_elm_list)
            }
            fn shortcut(&self) -> char {
                $shortcut
            }
            $($extra)*
        }
    };
}

/// `CircuitElm.dump()` for a type with an overridden flags value.
///
/// `OpAmpElm.dump()` sets `FLAG_GAIN` before writing itself out, so a saved
/// op-amp records the flag and reloading it keeps the dumped gain. The trait's
/// `dump` takes `&self`, so the flag is folded into the text instead of the
/// stored field — the file is byte-identical either way.
fn dump_header(t: i32, flags: i32, b: &Base) -> String {
    let ts = if t < 127 {
        ((t as u8) as char).to_string()
    } else {
        t.to_string()
    };
    format!("{ts} {} {} {} {} {}", b.x, b.y, b.x2, b.y2, flags)
}

// ===========================================================================
// OpAmpElm
// ===========================================================================

/// `OpAmpElm.FLAG_SWAP`.
pub const OPAMP_FLAG_SWAP: i32 = 1;
/// `OpAmpElm.FLAG_SMALL`.
pub const OPAMP_FLAG_SMALL: i32 = 2;
/// `OpAmpElm.FLAG_LOWGAIN`.
pub const OPAMP_FLAG_LOWGAIN: i32 = 4;
/// `OpAmpElm.FLAG_GAIN` — "a gain was saved, do not recompute it".
pub const OPAMP_FLAG_GAIN: i32 = 8;

/// `OpAmpElm`, and the `OpAmpSwapElm` variant selected by [`OPAMP_FLAG_SWAP`].
///
/// The two Java classes share a dump type (`'a'`), and `createCe` always built
/// the plain one; the swap flag lives in `flags`.
pub struct OpAmpElm {
    pub base: Base,
    pub opsize: i32,
    pub opheight: i32,
    pub opwidth: i32,
    pub max_out: f64,
    pub min_out: f64,
    pub gain: f64,
    /// Unused by the simulation, kept so the file format is unchanged.
    pub gbw: f64,
    pub lastvd: f64,
    pub in1p: [Point; 2],
    pub in2p: [Point; 2],
    pub textp: [Point; 2],
    pub triangle: Polygon,
}

impl OpAmpElm {
    pub fn new(x: i32, y: i32, swap: bool, grid_size: i32) -> Self {
        let mut e = OpAmpElm {
            base: Base::at(x, y),
            opsize: 2,
            opheight: 16,
            opwidth: 26,
            max_out: 15.0,
            min_out: -15.0,
            gain: 100000.0,
            gbw: 1e6,
            lastvd: 0.0,
            in1p: [Point::new(0, 0); 2],
            in2p: [Point::new(0, 0); 2],
            textp: [Point::new(0, 0); 2],
            triangle: Polygon::new(),
        };
        e.base.no_diagonal = true;
        e.base.flags = OPAMP_FLAG_GAIN | if swap { OPAMP_FLAG_SWAP } else { 0 };
        e.set_size(if grid_size == 8 { 1 } else { 2 });
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = OpAmpElm::new(x1, y1, f & OPAMP_FLAG_SWAP != 0, 16);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        // `CircuitElm`'s constructor allocated the three voltage slots before
        // the dumped input voltages are read back.
        e.base.alloc(3);
        e.max_out = 15.0;
        e.min_out = -15.0;
        e.gbw = 1e6;
        // The original wrapped all six reads in one try/catch, so an old file
        // that stops early keeps the defaults for everything after the gap.
        if let Some(v) = toks.next_f64() {
            e.max_out = v;
        }
        if let Some(v) = toks.next_f64() {
            e.min_out = v;
        }
        if let Some(v) = toks.next_f64() {
            e.gbw = v;
        }
        if let Some(v) = toks.next_f64() {
            e.base.volts[0] = v;
        }
        if let Some(v) = toks.next_f64() {
            e.base.volts[1] = v;
        }
        if let Some(v) = toks.next_f64() {
            e.gain = v;
        }
        e.base.no_diagonal = true;
        e.set_size(if f & OPAMP_FLAG_SMALL != 0 { 1 } else { 2 });
        e.set_gain();
        e
    }

    /// `setGain()`.
    pub fn set_gain(&mut self) {
        if self.base.flags & OPAMP_FLAG_GAIN != 0 {
            return;
        }
        // gain of 100000 breaks e-amp-dfdx.txt; gain was 1000, but it broke
        // amp-schmitt.txt.
        self.gain = if self.base.flags & OPAMP_FLAG_LOWGAIN != 0 {
            1000.0
        } else {
            100000.0
        };
    }

    /// `setSize(s)`.
    pub fn set_size(&mut self, s: i32) {
        self.opsize = s;
        self.opheight = 8 * s;
        self.opwidth = 13 * s;
        self.base.flags =
            (self.base.flags & !OPAMP_FLAG_SMALL) | if s == 1 { OPAMP_FLAG_SMALL } else { 0 };
    }

    fn swapped(&self) -> bool {
        self.base.flags & OPAMP_FLAG_SWAP != 0
    }
}

impl Elm for OpAmpElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::OpAmp
    }
    fn dump_type(&self) -> i32 {
        'a' as i32
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {} {} {} {} {}",
            dump_header('a' as i32, self.base.flags | OPAMP_FLAG_GAIN, &self.base),
            self.max_out,
            self.min_out,
            self.gbw,
            self.base.volts[0],
            self.base.volts[1],
            self.gain
        )
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn post_count(&self) -> usize {
        3
    }

    fn post(&self, n: usize) -> Point {
        match n {
            0 => self.in1p[0],
            1 => self.in2p[0],
            _ => self.base.point2,
        }
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn set_points(&mut self) {
        self.base_set_points();
        // The original grew the symbol while it was being dragged out past 150
        // units. `setPoints` has no drag hook here, so the configured size is
        // kept; nothing about the solution depends on it.
        let mut ww = self.opwidth;
        if ww as f64 > self.base.dn / 2.0 {
            ww = (self.base.dn / 2.0) as i32;
        }
        self.calc_leads(ww * 2);
        let mut hs = self.opheight * self.base.dsign;
        if self.swapped() {
            hs = -hs;
        }
        let (lead1, lead2, point1, point2) = (
            self.base.lead1,
            self.base.lead2,
            self.base.point1,
            self.base.point2,
        );
        let (a0, b0) = interp_point2(point1, point2, 0.0, hs as f64);
        self.in1p[0] = a0;
        self.in2p[0] = b0;
        let (a1, b1) = interp_point2(lead1, lead2, 0.0, hs as f64);
        self.in1p[1] = a1;
        self.in2p[1] = b1;
        let (t0, t1) = interp_point2(lead1, lead2, 0.2, hs as f64);
        self.textp[0] = t0;
        self.textp[1] = t1;
        let (p0, p1) = interp_point2(lead1, lead2, 0.0, (hs * 2) as f64);
        self.triangle = Polygon::new();
        self.triangle.add_point(p0.x, p0.y);
        self.triangle.add_point(p1.x, p1.y);
        self.triangle.add_point(lead2.x, lead2.y);
    }

    fn stamp(&mut self, st: &mut State) {
        let vn = st.node_count() + self.base.volt_source;
        st.stamp_non_linear(vn);
        st.stamp_matrix(self.base.nodes[2], vn, 1.0);
    }

    // The two branches both clear `converged`, which is what the original
    // wrote; keeping them separate keeps the comment on the second one.
    #[allow(clippy::if_same_then_else)]
    fn do_step(&mut self, st: &mut State) {
        let vd = self.base.volts[1] - self.base.volts[0];
        if (self.lastvd - vd).abs() > 0.1 {
            st.converged = false;
        } else if self.base.volts[2] > self.max_out + 0.1 || self.base.volts[2] < self.min_out - 0.1
        {
            st.converged = false;
        }
        let mut x = 0.0;
        let vn = st.node_count() + self.base.volt_source;
        let dx;
        // The random test is what lets the solver leave a saturated state when
        // the input is exactly on the threshold; it is one of the few places
        // randomness enters the solution.
        if vd >= self.max_out / self.gain && (self.lastvd >= 0.0 || st.getrand(4) == 1) {
            dx = 1e-4;
            x = self.max_out - dx * self.max_out / self.gain;
        } else if vd <= self.min_out / self.gain && (self.lastvd <= 0.0 || st.getrand(4) == 1) {
            dx = 1e-4;
            x = self.min_out - dx * self.min_out / self.gain;
        } else {
            dx = self.gain;
        }
        st.stamp_matrix(vn, self.base.nodes[0], dx);
        st.stamp_matrix(vn, self.base.nodes[1], -dx);
        st.stamp_matrix(vn, self.base.nodes[2], 1.0);
        st.stamp_right_side(vn, x);
        self.lastvd = vd;
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n1: usize) -> bool {
        n1 == 2
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[2] - self.base.volts[1]
    }

    fn get_power(&self) -> f64 {
        self.base.volts[2] * self.base.current
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 2 {
            -self.base.current
        } else {
            0.0
        }
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "op-amp".to_string();
        arr[1] = format!("V+ = {}", units::get_voltage_text(self.base.volts[1]));
        arr[2] = format!("V- = {}", units::get_voltage_text(self.base.volts[0]));
        // The solution sometimes overshoots a little to help convergence; the
        // original hides that here.
        let vo = self.base.volts[2].clamp(self.min_out, self.max_out);
        arr[3] = format!("Vout = {}", units::get_voltage_text(vo));
        arr[4] = format!("Iout = {}", units::get_current_text(-self.base.current));
        arr[5] = format!(
            "range = {} to {}",
            units::get_voltage_text(self.min_out),
            units::get_voltage_text(self.max_out)
        );
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let opheight = self.opheight;
        let (point1, point2, lead2) = (self.base.point1, self.base.point2, self.base.lead2);
        self.set_bbox_pts(point1, point2, (opheight * 2) as f64);
        let hl = self.needs_highlight(ctx);

        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, self.in1p[0], self.in1p[1]);
        let c = ctx.voltage_color(self.base.volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, self.in2p[0], self.in2p[1]);
        let c = ctx.voltage_color(self.base.volts[2], hl);
        d.set_color(&c);
        draw_thick_line(d, lead2, point2);

        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        if let Some(pc) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&pc);
        }
        draw_thick_polygon(d, &self.triangle.xpoints, &self.triangle.ypoints);

        let (size, bold) = ctx.s.units_font;
        d.set_font(size, bold);
        draw_centered_text(d, "-", self.textp[0].x, self.textp[0].y - 2);
        draw_centered_text(d, "+", self.textp[1].x, self.textp[1].y);

        let cc = self.update_dot_count(ctx);
        self.draw_dots_range(d, ctx, point2, lead2, cc);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        // Java's ranges: 1..20, -20..0, 10..1000000. `EditInfo` carries no
        // bounds, so the guards live in `set_edit_value`.
        match n {
            0 => Some(EditInfo::text("Max Output (V)", self.max_out)),
            1 => Some(EditInfo::text("Min Output (V)", self.min_out)),
            2 => Some(EditInfo::text("Gain", self.gain)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 {
            self.max_out = ei.value;
        }
        if n == 1 {
            self.min_out = ei.value;
        }
        if n == 2 && ei.value > 0.0 {
            self.gain = ei.value;
        }
    }

    fn shortcut(&self) -> char {
        'a'
    }
}

/// `OpAmpSwapElm` — an op-amp with the inputs the other way up.
///
/// `constructElement` builds this for the "＋ on top" menu entry; `createCe`
/// always builds the plain class, which is why it is a flag rather than a
/// second dump type.
pub struct OpAmpSwapElm {
    pub op: OpAmpElm,
}

impl OpAmpSwapElm {
    pub fn new(x: i32, y: i32) -> Self {
        OpAmpSwapElm {
            op: OpAmpElm::new(x, y, true, 16),
        }
    }
}

impl Elm for OpAmpSwapElm {
    fn base(&self) -> &Base {
        &self.op.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.op.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::OpAmpSwap
    }
    fn dump_type(&self) -> i32 {
        'a' as i32
    }
    fn dump(&self) -> String {
        self.op.dump()
    }
    fn non_linear(&self) -> bool {
        true
    }
    fn post_count(&self) -> usize {
        self.op.post_count()
    }
    fn post(&self, n: usize) -> Point {
        self.op.post(n)
    }
    fn voltage_source_count(&self) -> usize {
        1
    }
    fn set_points(&mut self) {
        self.op.set_points();
    }
    fn stamp(&mut self, st: &mut State) {
        self.op.stamp(st);
    }
    fn do_step(&mut self, st: &mut State) {
        self.op.do_step(st);
    }
    fn connection(&self, n1: usize, n2: usize) -> bool {
        self.op.connection(n1, n2)
    }
    fn has_ground_connection(&self, n1: usize) -> bool {
        self.op.has_ground_connection(n1)
    }
    fn get_voltage_diff(&self) -> f64 {
        self.op.get_voltage_diff()
    }
    fn get_power(&self) -> f64 {
        self.op.get_power()
    }
    fn get_current_into_node(&self, n: usize) -> f64 {
        self.op.get_current_into_node(n)
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        self.op.get_info(arr);
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.op.draw(d, ctx);
    }
    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        self.op.edit_info(n)
    }
    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, st: &mut State) {
        self.op.set_edit_value(n, ei, st);
    }
    fn shortcut(&self) -> char {
        'A'
    }
}

// ===========================================================================
// Analog switches
// ===========================================================================

/// `AnalogSwitchElm.FLAG_INVERT` — "normally closed".
pub const ANALOG_SWITCH_FLAG_INVERT: i32 = 1;

/// The drag rule `AnalogSwitchElm` and `TriStateElm` share: where defining
/// point `n` may go when pulled towards `(x, y)`. Always horizontal or
/// vertical, and only at lengths whose half is a whole number of grid squares,
/// so the control pin halfway along lands on the grid; `None` for any other
/// length, which leaves the part as it was.
fn control_pin_on_grid(b: &Base, grid_size: i32, n: usize, x: i32, y: i32) -> Option<(i32, i32)> {
    let (nx, ny) = b.straightened(n, x, y);
    let (fx, fy) = if n == 0 { (b.x2, b.y2) } else { (b.x, b.y) };
    let length = (fx - nx).abs() + (fy - ny).abs();
    ((length / 2) % grid_size == 0).then_some((nx, ny))
}

/// `AnalogSwitchElm`.
pub struct AnalogSwitchElm {
    pub base: Base,
    pub resistance: f64,
    pub r_on: f64,
    pub r_off: f64,
    pub open: bool,
    pub point3: Point,
    pub lead3: Point,
}

impl AnalogSwitchElm {
    pub fn new(x: i32, y: i32) -> Self {
        AnalogSwitchElm {
            base: Base::at(x, y),
            resistance: 0.0,
            r_on: 20.0,
            r_off: 1e10,
            open: false,
            point3: Point::new(0, 0),
            lead3: Point::new(0, 0),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = AnalogSwitchElm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        // Old saves stop after the flags word; the defaults then stand.
        if let Some(v) = toks.next_f64() {
            e.r_on = v;
        }
        if let Some(v) = toks.next_f64() {
            e.r_off = v;
        }
        e
    }

    fn inverted(&self) -> bool {
        self.base.flags & ANALOG_SWITCH_FLAG_INVERT != 0
    }

    /// `AnalogSwitchElm.dump()`, shared with `AnalogSwitch2Elm`.
    ///
    /// Java's `AnalogSwitch2Elm` inherits this method, and its `super.dump()`
    /// writes the overridden `getDumpType()` (160). The port's
    /// `AnalogSwitch2Elm::dump` called `AnalogSwitchElm::dump`, which wrote
    /// 159, so an SPDT switch reloaded as an SPST one.
    pub fn dump_with_type(&self, t: i32) -> String {
        let ts = if t < 127 {
            ((t as u8) as char).to_string()
        } else {
            t.to_string()
        };
        let b = &self.base;
        format!(
            "{ts} {} {} {} {} {} {} {}",
            b.x, b.y, b.x2, b.y2, b.flags, self.r_on, self.r_off
        )
    }
}

/// The parts of `AnalogSwitchElm` that `AnalogSwitch2Elm` also uses.
fn analog_switch_edit_info(flags: i32, r_on: f64, r_off: f64, n: usize) -> Option<EditInfo> {
    match n {
        0 => Some(EditInfo::checkbox(
            "Normally closed",
            0.0,
            flags & ANALOG_SWITCH_FLAG_INVERT != 0,
        )),
        1 => Some(EditInfo::text("On Resistance (ohms)", r_on)),
        2 => Some(EditInfo::text("Off Resistance (ohms)", r_off)),
        _ => None,
    }
}

impl Elm for AnalogSwitchElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::AnalogSwitchElm
    }
    fn dump_type(&self) -> i32 {
        159
    }

    fn dump(&self) -> String {
        self.dump_with_type(self.dump_type())
    }

    fn post_count(&self) -> usize {
        3
    }

    fn post(&self, n: usize) -> Point {
        match n {
            0 => self.base.point1,
            1 => self.base.point2,
            _ => self.point3,
        }
    }

    /// `AnalogSwitchElm.drag`.
    fn drag(&mut self, grid_size: i32, x: i32, y: i32) {
        if let Some((nx, ny)) = control_pin_on_grid(&self.base, grid_size, 1, x, y) {
            self.base.x2 = nx;
            self.base.y2 = ny;
            self.set_points();
        }
    }

    fn resize(&mut self, grid_size: i32, n: usize, x: i32, y: i32) -> bool {
        match control_pin_on_grid(&self.base, grid_size, n, x, y) {
            Some((nx, ny)) => self.move_point(n, nx, ny),
            None => false,
        }
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(32);
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.point3 = interp_point_offset(point1, point2, 0.5, -16.0);
        self.lead3 = interp_point_offset(point1, point2, 0.5, -8.0);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        self.base.current = (self.base.volts[0] - self.base.volts[1]) / self.resistance;
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn stamp(&mut self, st: &mut State) {
        st.stamp_non_linear(self.base.nodes[0]);
        st.stamp_non_linear(self.base.nodes[1]);
    }

    fn do_step(&mut self, st: &mut State) {
        self.open = self.base.volts[2] < 2.5;
        if self.inverted() {
            self.open = !self.open;
        }
        self.resistance = if self.open { self.r_off } else { self.r_on };
        st.stamp_resistor(self.base.nodes[0], self.base.nodes[1], self.resistance);
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        if n1 == 2 || n2 == 2 {
            return false;
        }
        true
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 2 {
            return 0.0;
        }
        if n == 0 {
            return -self.base.current;
        }
        self.base.current
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "analog switch".to_string();
        arr[1] = if self.open { "open" } else { "closed" }.to_string();
        arr[2] = format!("Vd = {}", units::get_voltage_dtext(self.get_voltage_diff()));
        arr[3] = format!("I = {}", units::get_current_dtext(self.get_current()));
        arr[4] = format!("Vc = {}", units::get_voltage_text(self.base.volts[2]));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let openhs = 16.0;
        let hs = if self.open { openhs } else { 0.0 };
        let (point1, point2, lead1, lead2) = (
            self.base.point1,
            self.base.point2,
            self.base.lead1,
            self.base.lead2,
        );
        self.set_bbox_pts(point1, point2, openhs);
        self.draw2leads(d, ctx);

        let c = ctx.s.light_gray_color.clone();
        d.set_color(&c);
        let ps = interp_point_offset(lead1, lead2, 1.0, hs);
        draw_thick_line(d, lead1, ps);

        let c = ctx.voltage_color(self.base.volts[2], self.needs_highlight(ctx));
        d.set_color(&c);
        draw_thick_line(d, self.point3, self.lead3);

        if !self.open {
            self.do_dots(d, ctx);
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        analog_switch_edit_info(self.base.flags, self.r_on, self.r_off, n)
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 {
            self.base.flags = if ei.checked() {
                self.base.flags | ANALOG_SWITCH_FLAG_INVERT
            } else {
                self.base.flags & !ANALOG_SWITCH_FLAG_INVERT
            };
        }
        if n == 1 && ei.value > 0.0 {
            self.r_on = ei.value;
        }
        if n == 2 && ei.value > 0.0 {
            self.r_off = ei.value;
        }
    }
}

/// `AnalogSwitch2Elm` — the SPDT variant.
pub struct AnalogSwitch2Elm {
    pub sw: AnalogSwitchElm,
    pub swposts: [Point; 2],
    pub swpoles: [Point; 2],
    pub ctl_point: Point,
}

const ANALOG_SWITCH2_OPENHS: f64 = 16.0;

impl AnalogSwitch2Elm {
    pub fn new(x: i32, y: i32) -> Self {
        AnalogSwitch2Elm {
            sw: AnalogSwitchElm::new(x, y),
            swposts: [Point::new(0, 0); 2],
            swpoles: [Point::new(0, 0); 2],
            ctl_point: Point::new(0, 0),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        AnalogSwitch2Elm {
            sw: AnalogSwitchElm::undump(x1, y1, x2, y2, f, toks),
            swposts: [Point::new(0, 0); 2],
            swpoles: [Point::new(0, 0); 2],
            ctl_point: Point::new(0, 0),
        }
    }
}

impl Elm for AnalogSwitch2Elm {
    fn base(&self) -> &Base {
        &self.sw.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.sw.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::AnalogSwitchElm
    }
    fn dump_type(&self) -> i32 {
        160
    }
    fn dump(&self) -> String {
        // Java inherits `AnalogSwitchElm.dump()`, whose `super.dump()` emits
        // this class's `getDumpType()` (160), not the parent's 159.
        self.sw.dump_with_type(self.dump_type())
    }
    fn non_linear(&self) -> bool {
        true
    }
    fn post_count(&self) -> usize {
        4
    }
    fn post(&self, n: usize) -> Point {
        if n == 0 {
            self.sw.base.point1
        } else if n == 3 {
            self.ctl_point
        } else {
            self.swposts[n - 1]
        }
    }
    /// Inherited from `AnalogSwitchElm.drag`.
    fn drag(&mut self, grid_size: i32, x: i32, y: i32) {
        if let Some((nx, ny)) = control_pin_on_grid(&self.sw.base, grid_size, 1, x, y) {
            self.sw.base.x2 = nx;
            self.sw.base.y2 = ny;
            self.set_points();
        }
    }

    fn resize(&mut self, grid_size: i32, n: usize, x: i32, y: i32) -> bool {
        match control_pin_on_grid(&self.sw.base, grid_size, n, x, y) {
            Some((nx, ny)) => self.move_point(n, nx, ny),
            None => false,
        }
    }

    fn set_points(&mut self) {
        self.sw.set_points();
        self.sw.calc_leads(32);
        let (lead1, lead2, point1, point2) = (
            self.sw.base.lead1,
            self.sw.base.lead2,
            self.sw.base.point1,
            self.sw.base.point2,
        );
        let (a, b) = interp_point2(lead1, lead2, 1.0, ANALOG_SWITCH2_OPENHS);
        self.swpoles[0] = a;
        self.swpoles[1] = b;
        let (c, dd) = interp_point2(point1, point2, 1.0, ANALOG_SWITCH2_OPENHS);
        self.swposts[0] = c;
        self.swposts[1] = dd;
        self.ctl_point = interp_point_offset(point1, point2, 0.5, ANALOG_SWITCH2_OPENHS);
    }
    fn calculate_current(&mut self, _st: &mut State) {
        let v = self.sw.base.volts.clone();
        self.sw.base.current = if self.sw.open {
            (v[0] - v[2]) / self.sw.r_on
        } else {
            (v[0] - v[1]) / self.sw.r_on
        };
    }
    fn stamp(&mut self, st: &mut State) {
        st.stamp_non_linear(self.sw.base.nodes[0]);
        st.stamp_non_linear(self.sw.base.nodes[1]);
        st.stamp_non_linear(self.sw.base.nodes[2]);
    }
    fn do_step(&mut self, st: &mut State) {
        self.sw.open = self.sw.base.volts[3] < 2.5;
        if self.sw.inverted() {
            self.sw.open = !self.sw.open;
        }
        let n = self.sw.base.nodes.clone();
        if self.sw.open {
            st.stamp_resistor(n[0], n[2], self.sw.r_on);
            st.stamp_resistor(n[0], n[1], self.sw.r_off);
        } else {
            st.stamp_resistor(n[0], n[1], self.sw.r_on);
            st.stamp_resistor(n[0], n[2], self.sw.r_off);
        }
    }
    fn connection(&self, n1: usize, n2: usize) -> bool {
        !(n1 == 3 || n2 == 3)
    }
    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 0 {
            return -self.sw.base.current;
        }
        let position = if self.sw.open { 1 } else { 0 };
        if n == position + 1 {
            return self.sw.base.current;
        }
        0.0
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "analog switch (SPDT)".to_string();
        arr[1] = format!("I = {}", units::get_current_dtext(self.sw.get_current()));
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2, lead1) =
            (self.sw.base.point1, self.sw.base.point2, self.sw.base.lead1);
        self.set_bbox_pts(point1, point2, ANALOG_SWITCH2_OPENHS);

        let c = ctx.voltage_color(self.sw.base.volts[0], self.needs_highlight(ctx));
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);

        let c = ctx.voltage_color(self.sw.base.volts[1], self.needs_highlight(ctx));
        d.set_color(&c);
        draw_thick_line(d, self.swpoles[0], self.swposts[0]);

        let c = ctx.voltage_color(self.sw.base.volts[2], self.needs_highlight(ctx));
        d.set_color(&c);
        draw_thick_line(d, self.swpoles[1], self.swposts[1]);

        let c = ctx.s.light_gray_color.clone();
        d.set_color(&c);
        let position = if self.sw.open { 1 } else { 0 };
        draw_thick_line(d, lead1, self.swpoles[position]);

        let cc = self.sw.update_dot_count(ctx);
        self.sw.draw_dots_range(d, ctx, point1, lead1, cc);
        self.sw
            .draw_dots_range(d, ctx, self.swpoles[position], self.swposts[position], cc);
        // `drawPosts` here must use the four-post list, not the parent's three.
        if ctx.drag_elm.is_none() && !self.needs_highlight(ctx) {
            return;
        }
        let white = ctx.s.white_color.clone();
        for i in 0..4 {
            let p = self.post(i);
            crate::elm::draw_post(d, p, &white);
        }
    }
    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        analog_switch_edit_info(self.sw.base.flags, self.sw.r_on, self.sw.r_off, n)
    }
    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 {
            self.sw.base.flags = if ei.checked() {
                self.sw.base.flags | ANALOG_SWITCH_FLAG_INVERT
            } else {
                self.sw.base.flags & !ANALOG_SWITCH_FLAG_INVERT
            };
        }
        if n == 1 && ei.value > 0.0 {
            self.sw.r_on = ei.value;
        }
        if n == 2 && ei.value > 0.0 {
            self.sw.r_off = ei.value;
        }
    }
}

// ===========================================================================
// Schmitt triggers
// ===========================================================================

/// `InvertingSchmittElm` — a comparator with two thresholds and a slew limit.
pub struct InvertingSchmittElm {
    pub base: Base,
    /// Volts per nanosecond.
    pub slew_rate: f64,
    pub lower_trigger: f64,
    pub upper_trigger: f64,
    pub state: bool,
    pub logic_on_level: f64,
    pub logic_off_level: f64,
    pub gate_poly: Polygon,
    pub symbol_poly: Polygon,
    pub pcircle: Point,
}

impl InvertingSchmittElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = InvertingSchmittElm {
            base: Base::at(x, y),
            slew_rate: 0.5,
            lower_trigger: 1.66,
            upper_trigger: 3.33,
            state: false,
            logic_on_level: 5.0,
            logic_off_level: 0.0,
            gate_poly: Polygon::new(),
            symbol_poly: Polygon::new(),
            pcircle: Point::new(0, 0),
        };
        e.base.no_diagonal = true;
        e
    }

    /// `InvertingSchmittElm.dump()`, shared with `SchmittElm`.
    ///
    /// The Java `SchmittElm.dump()` is inherited: its `super.dump()` writes the
    /// overridden `getDumpType()` (182), not the parent's 183. The port's
    /// `SchmittElm::dump` called `InvertingSchmittElm::dump`, so a Schmitt
    /// trigger saved as an inverting one.
    pub fn dump_with_type(&self, t: i32) -> String {
        let ts = if t < 127 {
            ((t as u8) as char).to_string()
        } else {
            t.to_string()
        };
        let b = &self.base;
        format!(
            "{ts} {} {} {} {} {} {} {} {} {} {}",
            b.x,
            b.y,
            b.x2,
            b.y2,
            b.flags,
            self.slew_rate,
            self.lower_trigger,
            self.upper_trigger,
            self.logic_on_level,
            self.logic_off_level
        )
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = InvertingSchmittElm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        if let Some(v) = toks.next_f64() {
            e.slew_rate = v;
        }
        if let Some(v) = toks.next_f64() {
            e.lower_trigger = v;
        }
        if let Some(v) = toks.next_f64() {
            e.upper_trigger = v;
        }
        if let Some(v) = toks.next_f64() {
            e.logic_on_level = v;
        }
        if let Some(v) = toks.next_f64() {
            e.logic_off_level = v;
        }
        e
    }

    /// `setEditValue` reorders the two thresholds after every edit so that the
    /// upper one is always the larger. The original tracked the two pending
    /// values in fields written by `getEditInfo`; here they are read from the
    /// current thresholds, which is the same thing whenever the dialog is
    /// rebuilt between edits — which it is.
    fn apply_thresholds(&mut self, n: usize, value: f64) {
        let mut lower = self.lower_trigger;
        let mut upper = self.upper_trigger;
        if n == 0 {
            lower = value;
        }
        if n == 1 {
            upper = value;
        }
        if lower > upper {
            self.upper_trigger = lower;
            self.lower_trigger = upper;
        } else {
            self.upper_trigger = upper;
            self.lower_trigger = lower;
        }
    }
}

/// The `InvertingSchmittElm` edit rows, shared with `SchmittElm`.
fn schmitt_edit_info(e: &InvertingSchmittElm, n: usize) -> Option<EditInfo> {
    match n {
        0 => Some(EditInfo::text("Lower threshold (V)", e.lower_trigger)),
        1 => Some(EditInfo::text("Upper threshold (V)", e.upper_trigger)),
        2 => Some(EditInfo::text("Slew Rate (V/ns)", e.slew_rate)),
        3 => Some(EditInfo::text("High Voltage (V)", e.logic_on_level)),
        4 => Some(EditInfo::text("Low Voltage (V)", e.logic_off_level)),
        _ => None,
    }
}

fn schmitt_set_edit_value(e: &mut InvertingSchmittElm, n: usize, ei: &EditInfo) {
    match n {
        0 | 1 => e.apply_thresholds(n, ei.value),
        2 => e.slew_rate = ei.value,
        3 => e.logic_on_level = ei.value,
        4 => e.logic_off_level = ei.value,
        _ => {}
    }
}

/// `InvertingSchmittElm.setPoints`.
fn schmitt_set_points(e: &mut InvertingSchmittElm) {
    e.base_set_points();
    let hs = 16.0;
    let mut ww = 16.0;
    if ww > e.base.dn / 2.0 {
        ww = e.base.dn / 2.0;
    }
    let (point1, point2) = (e.base.point1, e.base.point2);
    e.base.lead1 = interp_point_offset(point1, point2, 0.5 - ww / e.base.dn, 0.0);
    e.base.lead2 = interp_point_offset(point1, point2, 0.5 + (ww + 2.0) / e.base.dn, 0.0);
    // The triangle is the inversion bubble's neighbour: `pcircle` sits on the
    // output side of it.
    e.pcircle = interp_point_offset(point1, point2, 0.5 + (ww - 2.0) / e.base.dn, 0.0);
    let (a, b) = interp_point2(e.base.lead1, e.base.lead2, 0.0, hs);
    let c = interp_point_offset(point1, point2, 0.5 + (ww - 5.0) / e.base.dn, 0.0);
    e.gate_poly = Polygon::new();
    for p in [a, b, c] {
        e.gate_poly.add_point(p.x, p.y);
    }
    e.symbol_poly = e.schmitt_polygon(1.0, 0.3);
    e.set_bbox_pts(point1, point2, hs);
}

fn schmitt_draw(e: &mut InvertingSchmittElm, d: &mut DisplayList, ctx: &mut DrawCtx, circle: bool) {
    e.draw_posts(d, ctx);
    e.draw2leads(d, ctx);
    let hl = e.needs_highlight(ctx);
    let c = if hl {
        ctx.s.select_color.clone()
    } else {
        ctx.s.light_gray_color.clone()
    };
    d.set_color(&c);
    draw_thick_polygon(d, &e.gate_poly.xpoints, &e.gate_poly.ypoints);
    d.set_line_width(2.0);
    draw_open_polygon(d, &e.symbol_poly.xpoints, &e.symbol_poly.ypoints);
    d.set_line_width(1.0);
    if circle {
        draw_thick_circle(d, e.pcircle.x as f64, e.pcircle.y as f64, 3.0);
    }
    let cc = e.update_dot_count(ctx);
    e.draw_dots_range(d, ctx, e.base.lead2, e.base.point2, cc);
}

impl Elm for InvertingSchmittElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::InvertingSchmitt
    }
    fn dump_type(&self) -> i32 {
        183
    }

    fn dump(&self) -> String {
        self.dump_with_type(self.dump_type())
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn set_points(&mut self) {
        schmitt_set_points(self);
    }

    fn stamp(&mut self, st: &mut State) {
        st.stamp_voltage_source_dynamic(0, self.base.nodes[1], self.base.volt_source as usize);
    }

    fn do_step(&mut self, st: &mut State) {
        let v0 = self.base.volts[1];
        let out;
        if self.state {
            // Output is high.
            if self.base.volts[0] > self.upper_trigger {
                self.state = false;
                out = self.logic_off_level;
            } else {
                out = self.logic_on_level;
            }
        } else {
            // Output is low.
            if self.base.volts[0] < self.lower_trigger {
                self.state = true;
                out = self.logic_on_level;
            } else {
                out = self.logic_off_level;
            }
        }
        let max_step = self.slew_rate * st.time_step * 1e9;
        let out = (v0 + max_step).min(out).max(v0 - max_step);
        st.update_voltage_source(0, self.base.nodes[1], self.base.volt_source as usize, out);
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "inverting Schmitt trigger".to_string();
        arr[1] = format!("Vi = {}", units::get_voltage_text(self.base.volts[0]));
        arr[2] = format!("Vo = {}", units::get_voltage_text(self.base.volts[1]));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        schmitt_draw(self, d, ctx, true);
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        schmitt_edit_info(self, n)
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        schmitt_set_edit_value(self, n, ei);
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n1: usize) -> bool {
        n1 == 1
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 1 {
            self.base.current
        } else {
            0.0
        }
    }
}

/// `SchmittElm` — the non-inverting Schmitt trigger.
pub struct SchmittElm {
    pub trigger: InvertingSchmittElm,
}

impl SchmittElm {
    pub fn new(x: i32, y: i32) -> Self {
        SchmittElm {
            trigger: InvertingSchmittElm::new(x, y),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        SchmittElm {
            trigger: InvertingSchmittElm::undump(x1, y1, x2, y2, f, toks),
        }
    }
}

impl Elm for SchmittElm {
    fn base(&self) -> &Base {
        &self.trigger.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.trigger.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Schmitt
    }
    fn dump_type(&self) -> i32 {
        182
    }
    fn dump(&self) -> String {
        // Java inherits `InvertingSchmittElm.dump()`, whose `super.dump()`
        // emits this class's `getDumpType()` (182), not the parent's 183.
        self.trigger.dump_with_type(self.dump_type())
    }
    fn voltage_source_count(&self) -> usize {
        1
    }
    fn set_points(&mut self) {
        // `SchmittElm.setPoints` runs the parent's version first (which is what
        // builds `symbolPoly` and the bounding box) and then re-derives the
        // leads and the gate triangle with its own offsets.
        schmitt_set_points(&mut self.trigger);
        let hs = 16.0;
        let mut ww = 16.0;
        if ww > self.trigger.base.dn / 2.0 {
            ww = self.trigger.base.dn / 2.0;
        }
        let (point1, point2) = (self.trigger.base.point1, self.trigger.base.point2);
        let dn = self.trigger.base.dn;
        self.trigger.base.lead1 = interp_point(point1, point2, 0.5 - ww / dn);
        self.trigger.base.lead2 = interp_point(point1, point2, 0.5 + (ww - 3.0) / dn);
        let (a, b) = interp_point2(self.trigger.base.lead1, self.trigger.base.lead2, 0.0, hs);
        let c = interp_point(point1, point2, 0.5 + (ww - 5.0) / dn);
        self.trigger.gate_poly = Polygon::new();
        for p in [a, b, c] {
            self.trigger.gate_poly.add_point(p.x, p.y);
        }
    }
    fn stamp(&mut self, st: &mut State) {
        st.stamp_voltage_source_dynamic(
            0,
            self.trigger.base.nodes[1],
            self.trigger.base.volt_source as usize,
        );
    }
    fn do_step(&mut self, st: &mut State) {
        let v0 = self.trigger.base.volts[1];
        let out;
        // The original's two branches look inverted with respect to the
        // inverting version, and the state still flips on the far threshold.
        // It is what the reference implementation does, so it is kept verbatim.
        if self.trigger.state {
            if self.trigger.base.volts[0] > self.trigger.upper_trigger {
                self.trigger.state = false;
                out = self.trigger.logic_on_level;
            } else {
                out = self.trigger.logic_off_level;
            }
        } else if self.trigger.base.volts[0] < self.trigger.lower_trigger {
            self.trigger.state = true;
            out = self.trigger.logic_off_level;
        } else {
            out = self.trigger.logic_on_level;
        }
        let max_step = self.trigger.slew_rate * st.time_step * 1e9;
        let out = (v0 + max_step).min(out).max(v0 - max_step);
        st.update_voltage_source(
            0,
            self.trigger.base.nodes[1],
            self.trigger.base.volt_source as usize,
            out,
        );
    }
    fn get_voltage_diff(&self) -> f64 {
        self.trigger.base.volts[0]
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "Schmitt Trigger".to_string();
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        schmitt_draw(&mut self.trigger, d, ctx, false);
    }
    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        schmitt_edit_info(&self.trigger, n)
    }
    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        schmitt_set_edit_value(&mut self.trigger, n, ei);
    }
    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }
    fn has_ground_connection(&self, n1: usize) -> bool {
        n1 == 1
    }
    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 1 {
            self.trigger.base.current
        } else {
            0.0
        }
    }
}

// ===========================================================================
// TriStateElm
// ===========================================================================

/// `TriStateElm` — a buffer whose output can be switched off.
pub struct TriStateElm {
    pub base: Base,
    pub resistance: f64,
    pub r_on: f64,
    pub r_off: f64,
    pub open: bool,
    pub point3: Point,
    pub lead3: Point,
    pub gate_poly: Polygon,
}

impl TriStateElm {
    pub fn new(x: i32, y: i32) -> Self {
        TriStateElm {
            base: Base::at(x, y),
            resistance: 0.0,
            r_on: 0.1,
            r_off: 1e10,
            open: false,
            point3: Point::new(0, 0),
            lead3: Point::new(0, 0),
            gate_poly: Polygon::new(),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = TriStateElm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        if let Some(v) = toks.next_f64() {
            e.r_on = v;
        }
        if let Some(v) = toks.next_f64() {
            e.r_off = v;
        }
        e
    }
}

impl Elm for TriStateElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::TriState
    }
    fn dump_type(&self) -> i32 {
        180
    }

    fn dump(&self) -> String {
        format!("{} {} {}", self.dump_base(), self.r_on, self.r_off)
    }

    fn post_count(&self) -> usize {
        3
    }

    fn internal_node_count(&self) -> usize {
        1
    }

    fn post(&self, n: usize) -> Point {
        match n {
            0 => self.base.point1,
            1 => self.base.point2,
            _ => self.point3,
        }
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    /// `TriStateElm.drag`.
    fn drag(&mut self, grid_size: i32, x: i32, y: i32) {
        if let Some((nx, ny)) = control_pin_on_grid(&self.base, grid_size, 1, x, y) {
            self.base.x2 = nx;
            self.base.y2 = ny;
            self.set_points();
        }
    }

    fn resize(&mut self, grid_size: i32, n: usize, x: i32, y: i32) -> bool {
        match control_pin_on_grid(&self.base, grid_size, n, x, y) {
            Some((nx, ny)) => self.move_point(n, nx, ny),
            None => false,
        }
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(32);
        let hs = 16.0;
        let mut ww = 16.0;
        if ww > self.base.dn / 2.0 {
            ww = self.base.dn / 2.0;
        }
        let (a, b) = interp_point2(self.base.lead1, self.base.lead2, 0.0, hs + 2.0);
        let c = interp_point_offset(
            self.base.point1,
            self.base.point2,
            0.5 + (ww - 2.0) / self.base.dn,
            0.0,
        );
        self.gate_poly = Polygon::new();
        for p in [a, b, c] {
            self.gate_poly.add_point(p.x, p.y);
        }
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.point3 = interp_point_offset(point1, point2, 0.5, -hs);
        self.lead3 = interp_point_offset(point1, point2, 0.5, -hs / 2.0);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        self.base.current = (self.base.volts[0] - self.base.volts[1]) / self.resistance;
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 1 {
            self.base.current
        } else {
            0.0
        }
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn stamp(&mut self, st: &mut State) {
        // The internal node carries a voltage source so the output can be 5 V,
        // 0 V, or disconnected without touching the input.
        st.stamp_voltage_source_dynamic(0, self.base.nodes[3], self.base.volt_source as usize);
        st.stamp_non_linear(self.base.nodes[3]);
        st.stamp_non_linear(self.base.nodes[1]);
    }

    fn do_step(&mut self, st: &mut State) {
        self.open = self.base.volts[2] < 2.5;
        self.resistance = if self.open { self.r_off } else { self.r_on };
        st.stamp_resistor(self.base.nodes[3], self.base.nodes[1], self.resistance);
        let v = if self.base.volts[0] > 2.5 { 5.0 } else { 0.0 };
        st.update_voltage_source(0, self.base.nodes[3], self.base.volt_source as usize, v);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "tri-state buffer".to_string();
        arr[1] = if self.open { "open" } else { "closed" }.to_string();
        arr[2] = format!("Vd = {}", units::get_voltage_dtext(self.get_voltage_diff()));
        arr[3] = format!("I = {}", units::get_current_dtext(self.get_current()));
        arr[4] = format!("Vc = {}", units::get_voltage_text(self.base.volts[2]));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hs = 16.0;
        let (point1, point2) = (self.base.point1, self.base.point2);
        self.set_bbox_pts(point1, point2, hs);
        self.draw2leads(d, ctx);
        let c = ctx.s.light_gray_color.clone();
        d.set_color(&c);
        draw_thick_polygon(d, &self.gate_poly.xpoints, &self.gate_poly.ypoints);
        let c = ctx.voltage_color(self.base.volts[2], self.needs_highlight(ctx));
        d.set_color(&c);
        draw_thick_line(d, self.point3, self.lead3);
        let cc = self.update_dot_count(ctx);
        self.draw_dots_range(d, ctx, self.base.lead2, point2, cc);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::text("On Resistance (ohms)", self.r_on)),
            1 => Some(EditInfo::text("Off Resistance (ohms)", self.r_off)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 && ei.value > 0.0 {
            self.r_on = ei.value;
        }
        if n == 1 && ei.value > 0.0 {
            self.r_off = ei.value;
        }
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n1: usize) -> bool {
        n1 == 1
    }
}

// ===========================================================================
// ChipElm — the pin-based base the controlled sources are built on
// ===========================================================================

/// `ChipElm.SIDE_N` / `SIDE_S` / `SIDE_W` / `SIDE_E`.
const SIDE_N: i32 = 0;
const SIDE_S: i32 = 1;
const SIDE_W: i32 = 2;
const SIDE_E: i32 = 3;

/// `ChipElm.FLAG_SMALL`.
const CHIP_FLAG_SMALL: i32 = 1;
/// `ChipElm.FLAG_FLIP_X`.
const CHIP_FLAG_FLIP_X: i32 = 1024;
/// `ChipElm.FLAG_FLIP_Y`.
const CHIP_FLAG_FLIP_Y: i32 = 2048;

/// `ChipElm.Pin`.
#[derive(Clone, Debug, Default)]
pub struct ChipPin {
    pub post: Point,
    pub stub: Point,
    pub text_loc: Point,
    pub pos: i32,
    pub side: i32,
    pub volt_source: i32,
    pub bubble_x: i32,
    pub bubble_y: i32,
    pub text: String,
    pub line_over: bool,
    pub bubble: bool,
    pub clock: bool,
    pub output: bool,
    pub value: bool,
    pub state: bool,
    pub selected: bool,
    pub curcount: f64,
    pub current: f64,
}

impl ChipPin {
    pub fn new(p: i32, s: i32, t: &str) -> Self {
        ChipPin {
            pos: p,
            side: s,
            text: t.to_string(),
            ..ChipPin::default()
        }
    }

    /// `ChipElm.Pin.fixName()`.
    pub fn fix_name(&mut self) {
        if let Some(rest) = self.text.strip_prefix('/') {
            self.text = rest.to_string();
            self.line_over = true;
        }
        if self.text.eq_ignore_ascii_case("clk") {
            self.text = String::new();
            self.clock = true;
        }
    }
}

/// `ChipElm` — the shared body of the pin-based elements.
///
/// The digital workstream owns the full `ChipElm` subclass set; this is the
/// slice of it the analog controlled sources need (pin layout, the chip
/// rectangle, and the label rendering), kept here so the two workstreams do not
/// have to land in a particular order.
pub struct ChipBase {
    pub csize: i32,
    pub cspc: i32,
    pub cspc2: i32,
    pub size_x: i32,
    pub size_y: i32,
    pub pins: Vec<ChipPin>,
    pub rect_x: [i32; 4],
    pub rect_y: [i32; 4],
    pub clock_x: Option<[i32; 3]>,
    pub clock_y: Option<[i32; 3]>,
    pub last_clock: bool,
}

impl Default for ChipBase {
    fn default() -> Self {
        Self::new()
    }
}

impl ChipBase {
    pub fn new() -> Self {
        ChipBase {
            csize: 2,
            cspc: 16,
            cspc2: 32,
            size_x: 2,
            size_y: 2,
            pins: Vec::new(),
            rect_x: [0; 4],
            rect_y: [0; 4],
            clock_x: None,
            clock_y: None,
            last_clock: false,
        }
    }

    /// `ChipElm.setSize(s)`.
    pub fn set_size(&mut self, s: i32, flags: &mut i32) {
        self.csize = s;
        self.cspc = 8 * s;
        self.cspc2 = self.cspc * 2;
        *flags &= !CHIP_FLAG_SMALL;
        if s == 1 {
            *flags |= CHIP_FLAG_SMALL;
        }
    }

    pub fn post_count(&self) -> usize {
        self.pins.len()
    }

    pub fn post(&self, n: usize) -> Point {
        self.pins
            .get(n)
            .map(|p| p.post)
            .unwrap_or_else(|| Point::new(0, 0))
    }

    /// `ChipElm.setPoints`. Returns the bounding box the original set.
    ///
    /// The original also grew the chip while it was being dragged out; there is
    /// no drag hook in `set_points`, so the configured size stands.
    pub fn set_points(&mut self, x: i32, y: i32, flags: i32) -> crate::geom::Rect {
        self.clock_x = None;
        self.clock_y = None;
        let cspc = self.cspc;
        let cspc2 = self.cspc2;
        let x0 = x + cspc2;
        let y0 = y;
        let xr = x0 - cspc;
        let yr = y0 - cspc;
        let xs = self.size_x * cspc2;
        let ys = self.size_y * cspc2;
        self.rect_x = [xr, xr + xs, xr + xs, xr];
        self.rect_y = [yr, yr, yr + ys, yr + ys];
        for i in 0..self.pins.len() {
            let (dx, dy, dax, day, sx, sy) = match self.pins[i].side {
                SIDE_N => (1, 0, 0, -1, 0, 0),
                SIDE_S => (1, 0, 0, 1, 0, ys - cspc2),
                SIDE_W => (0, 1, -1, 0, 0, 0),
                _ => (0, 1, 1, 0, xs - cspc2, 0),
            };
            self.layout_pin(i, x0, y0, dx, dy, dax, day, sx, sy, flags);
        }
        let mut r = crate::geom::Rect::new(0, 0, 0, 0);
        r.set_bounds(xr, yr, self.rect_x[2] - xr + 1, self.rect_y[2] - yr + 1);
        r
    }

    /// `ChipElm.Pin.setPoint`.
    #[allow(clippy::too_many_arguments)] // one argument per original parameter
    fn layout_pin(
        &mut self,
        i: usize,
        mut px: i32,
        mut py: i32,
        mut dx: i32,
        mut dy: i32,
        mut dax: i32,
        mut day: i32,
        mut sx: i32,
        mut sy: i32,
        flags: i32,
    ) {
        let cspc = self.cspc;
        let cspc2 = self.cspc2;
        let csize = self.csize;
        if flags & CHIP_FLAG_FLIP_X != 0 {
            dx = -dx;
            dax = -dax;
            px += cspc2 * (self.size_x - 1);
            sx = -sx;
        }
        if flags & CHIP_FLAG_FLIP_Y != 0 {
            dy = -dy;
            day = -day;
            py += cspc2 * (self.size_y - 1);
            sy = -sy;
        }
        let pos = self.pins[i].pos;
        let xa = px + cspc2 * dx * pos + sx;
        let ya = py + cspc2 * dy * pos + sy;
        let (bubble, clock) = {
            let p = &mut self.pins[i];
            p.post = Point::new(xa + dax * cspc2, ya + day * cspc2);
            p.stub = Point::new(xa + dax * cspc, ya + day * cspc);
            p.text_loc = Point::new(xa, ya);
            if p.bubble {
                p.bubble_x = xa + dax * 10 * csize;
                p.bubble_y = ya + day * 10 * csize;
            }
            (p.bubble, p.clock)
        };
        let _ = bubble;
        if clock {
            self.clock_x = Some([
                xa + dax * cspc - dx * cspc / 2,
                xa,
                xa + dax * cspc + dx * cspc / 2,
            ]);
            self.clock_y = Some([
                ya + day * cspc - dy * cspc / 2,
                ya,
                ya + day * cspc + dy * cspc / 2,
            ]);
        }
    }

    /// `ChipElm.getInfo`.
    pub fn chip_info(&self, name: &str, volts: &[f64], arr: &mut [String]) {
        arr[0] = name.to_string();
        let mut a = 1usize;
        for (i, p) in self.pins.iter().enumerate() {
            if a >= arr.len() {
                break;
            }
            if !arr[a].is_empty() {
                arr[a].push_str("; ");
            }
            let mut t = p.text.clone();
            if p.line_over {
                t.push('\'');
            }
            if p.clock {
                t = "Clk".to_string();
            }
            let v = volts.get(i).copied().unwrap_or(0.0);
            arr[a].push_str(&format!("{} = {}", t, units::get_voltage_text(v)));
            if i % 2 == 1 {
                a += 1;
            }
        }
    }

    /// `ChipElm.drawChip`.
    pub fn draw_chip(
        &mut self,
        d: &mut DisplayList,
        ctx: &mut DrawCtx,
        volts: &[f64],
        highlight: bool,
    ) {
        let (fsize, bold) = ctx.s.units_font;
        let sel_color = ctx.s.select_color.clone();
        let white = ctx.s.white_color.clone();
        let gray = ctx.s.light_gray_color.clone();
        for i in 0..self.pins.len() {
            d.set_font(fsize, bold);
            let (a, b, cur, bubble, bubble_x, bubble_y, selected, text, text_loc, line_over) = {
                let p = &mut self.pins[i];
                let cur = crate::elm::dot_count_add(p.current, p.curcount, ctx.s);
                p.curcount = cur;
                (
                    p.post,
                    p.stub,
                    cur,
                    p.bubble,
                    p.bubble_x,
                    p.bubble_y,
                    p.selected,
                    p.text.clone(),
                    p.text_loc,
                    p.line_over,
                )
            };
            let v = volts.get(i).copied().unwrap_or(0.0);
            let c = ctx.voltage_color(v, false);
            d.set_color(&c);
            draw_thick_line(d, a, b);
            let color = if ctx.s.conventional_current {
                crate::color::Color::YELLOW
            } else {
                crate::color::Color::CYAN
            };
            if ctx.s.dots_check && ctx.s.sim_running && cur != 0.0 {
                d.set_color(&color);
                draw_dots_between(d, b, a, cur);
            }
            if bubble {
                d.set_color(&white);
                draw_thick_circle(d, bubble_x as f64, bubble_y as f64, 1.0);
                d.set_color(&gray);
                draw_thick_circle(d, bubble_x as f64, bubble_y as f64, 3.0);
            }
            d.set_color(if selected { &sel_color } else { &white });
            // The original shrinks the font until the label fits the pin pitch.
            let mut fsz = 20.0;
            loop {
                let sw = ctx.measure(&text, fsz, bold);
                if sw > 20.0 && fsz > 4.0 {
                    fsz -= 2.0;
                    continue;
                }
                d.set_font(fsz, bold);
                d.set_text_align_center();
                d.draw_string(&text, text_loc.x, text_loc.y + (fsz / 2.0) as i32);
                d.set_text_align_start();
                if line_over {
                    let ya = text_loc.y - (fsz / 2.0) as i32;
                    d.draw_line(
                        text_loc.x - (sw / 2.0) as i32,
                        ya,
                        text_loc.x + (sw / 2.0) as i32,
                        ya,
                    );
                }
                break;
            }
        }
        let c = if highlight { sel_color } else { gray };
        d.set_color(&c);
        let (rx, ry) = (self.rect_x, self.rect_y);
        draw_thick_polygon(d, &rx, &ry);
        if let (Some(cx), Some(cy)) = (self.clock_x, self.clock_y) {
            d.draw_polyline(&cx, &cy);
        }
        let white = ctx.s.white_color.clone();
        for i in 0..self.pins.len() {
            let p = self.pins[i].post;
            crate::elm::draw_post(d, p, &white);
        }
    }
}

/// `CircuitElm.drawDots(g, pa, pb, pos)` for a chip pin's own points.
fn draw_dots_between(d: &mut DisplayList, pa: Point, pb: Point, pos: f64) {
    let dx = pb.x - pa.x;
    let dy = pb.y - pa.y;
    let dn = ((dx * dx + dy * dy) as f64).sqrt();
    if dn == 0.0 {
        return;
    }
    let ds = 16.0;
    let mut pos = pos % ds;
    if pos < 0.0 {
        pos += ds;
    }
    let mut di = pos;
    while di < dn {
        let x0 = (pa.x as f64 + di * dx as f64 / dn) as i32;
        let y0 = (pa.y as f64 + di * dy as f64 / dn) as i32;
        d.fill_rect(x0 - 2, y0 - 2, 4, 4);
        di += ds;
    }
}

// ===========================================================================
// VCCSElm and its subclasses
// ===========================================================================

/// `VCCSElm` — a current source whose output follows an expression.
pub struct VccsElm {
    pub base: Base,
    pub chip: ChipBase,
    pub gain: f64,
    pub input_count: usize,
    pub expr: Option<Expr>,
    pub expr_state: ExprState,
    pub expr_string: String,
    pub broken: bool,
    pub last_volts: Vec<f64>,
    /// Labels and output-ness of the two right-hand pins. `VCCSElm` has a pair
    /// of passive terminals there; `VCVSElm` drives its pair, so its `+` pin is
    /// the one that owns a voltage source.
    pub out_plus_label: String,
    pub out_minus_label: String,
    pub out_plus_is_output: bool,
}

impl VccsElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = VccsElm {
            base: Base::at(x, y),
            chip: ChipBase::new(),
            gain: 1.0,
            input_count: 2,
            expr: None,
            expr_state: ExprState::new(),
            expr_string: ".1*(a-b)".to_string(),
            broken: false,
            last_volts: vec![0.0; 2],
            out_plus_label: "C+".to_string(),
            out_minus_label: "C-".to_string(),
            out_plus_is_output: false,
        };
        e.base.no_diagonal = true;
        e.parse_expr();
        e.chip.set_size(2, &mut e.base.flags);
        e.setup_pins();
        e.alloc_nodes();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = VccsElm {
            base: Base::at_points(x1, y1, x2, y2, f),
            chip: ChipBase::new(),
            gain: 1.0,
            input_count: 0,
            expr: None,
            expr_state: ExprState::new(),
            expr_string: String::new(),
            broken: false,
            last_volts: Vec::new(),
            out_plus_label: "C+".to_string(),
            out_minus_label: "C-".to_string(),
            out_plus_is_output: false,
        };
        e.base.no_diagonal = true;
        e.chip.set_size(
            if f & CHIP_FLAG_SMALL != 0 { 1 } else { 2 },
            &mut e.base.flags,
        );
        // `ChipElm`'s constructor ran `setupPins` before the input count was
        // read, so nothing was consumed from the pin state list.
        e.setup_pins();
        e.alloc_nodes();
        e.input_count = toks.next_i32().unwrap_or(2).clamp(0, 8) as usize;
        e.expr_string = unescape(&toks.next().unwrap_or_else(|| ".1*(a-b)".to_string()));
        e.parse_expr();
        e.setup_pins();
        e.alloc_nodes();
        e
    }

    /// `VCCSElm.dump()`, parameterised by the subclass's `getDumpType()`.
    ///
    /// In Java this one method served `VCCSElm` (213), `VCVSElm` (212),
    /// `CCVSElm` (214) and `CCCSElm` (215) because `super.dump()` wrote the
    /// *virtual* type code. The port made each subclass call `VccsElm::dump`,
    /// which hard-codes 213, so all four save as a VCCS.
    pub fn dump_with_type(&self, t: i32) -> String {
        let ts = if t < 127 {
            ((t as u8) as char).to_string()
        } else {
            t.to_string()
        };
        let b = &self.base;
        format!(
            "{ts} {} {} {} {} {} {} {}",
            b.x,
            b.y,
            b.x2,
            b.y2,
            b.flags,
            self.input_count,
            escape(&self.expr_string)
        )
    }

    /// `parseExpr()`.
    pub fn parse_expr(&mut self) {
        self.expr = Expr::parse(&self.expr_string).ok();
    }

    /// `setExpr(String)`.
    pub fn set_expr(&mut self, s: &str) {
        self.expr_string = s.to_string();
        self.parse_expr();
    }

    pub fn setup_pins(&mut self) {
        self.chip.size_x = 2;
        self.chip.size_y = if self.input_count > 2 {
            self.input_count as i32
        } else {
            2
        };
        let mut pins = Vec::with_capacity(self.input_count + 2);
        for i in 0..self.input_count {
            pins.push(ChipPin::new(
                i as i32,
                SIDE_W,
                &((b'A' + i as u8) as char).to_string(),
            ));
        }
        let mut plus = ChipPin::new(0, SIDE_E, &self.out_plus_label.clone());
        plus.output = self.out_plus_is_output;
        pins.push(plus);
        pins.push(ChipPin::new(1, SIDE_E, &self.out_minus_label.clone()));
        self.chip.pins = pins;
        self.last_volts = vec![0.0; self.input_count];
        self.expr_state = ExprState::new();
    }

    /// `sign(a, b)`.
    fn sign(a: f64, b: f64) -> f64 {
        if a > 0.0 {
            b
        } else {
            -b
        }
    }

    /// `getConvergeLimit()`.
    fn converge_limit(st: &State) -> f64 {
        if st.sub_iterations < 10 {
            0.001
        } else if st.sub_iterations < 200 {
            0.01
        } else {
            0.1
        }
    }

    fn do_step_common(&mut self, st: &mut State) {
        if self.broken {
            let n = self.input_count;
            if n < self.chip.pins.len() {
                self.chip.pins[n].current = 0.0;
                self.chip.pins[n + 1].current = 0.0;
            }
            // Avoid a singular matrix.
            let (a, b) = (self.base.nodes[n], self.base.nodes[n + 1]);
            st.stamp_resistor(a, b, 1e8);
            return;
        }
        let converge_limit = Self::converge_limit(st);
        for i in 0..self.input_count {
            if (self.base.volts[i] - self.last_volts[i]).abs() > converge_limit {
                st.converged = false;
            }
        }
        if let Some(expr) = self.expr.take() {
            let mut expr = expr;
            for i in 0..self.input_count {
                self.expr_state.values[i] = self.base.volts[i];
            }
            self.expr_state.t = st.t;
            let v0 = -expr.eval(&mut self.expr_state);
            let mut rs = v0;
            for i in 0..self.input_count {
                let mut dv = self.base.volts[i] - self.last_volts[i];
                if dv.abs() < 1e-6 {
                    dv = 1e-6;
                }
                self.expr_state.values[i] = self.base.volts[i];
                let v = -expr.eval(&mut self.expr_state);
                self.expr_state.values[i] = self.base.volts[i] - dv;
                let v2 = -expr.eval(&mut self.expr_state);
                let mut dx = (v - v2) / dv;
                if dx.abs() < 1e-6 {
                    dx = Self::sign(dx, 1e-6);
                }
                let (a, b) = (
                    self.base.nodes[self.input_count],
                    self.base.nodes[self.input_count + 1],
                );
                st.stamp_vccs(a, b, self.base.nodes[i], 0, dx);
                rs -= dx * self.base.volts[i];
                self.expr_state.values[i] = self.base.volts[i];
            }
            let (a, b) = (
                self.base.nodes[self.input_count],
                self.base.nodes[self.input_count + 1],
            );
            st.stamp_current_source(a, b, rs);
            self.chip.pins[self.input_count].current = -v0;
            self.chip.pins[self.input_count + 1].current = v0;
            self.expr = Some(expr);
        }
        for i in 0..self.input_count {
            self.last_volts[i] = self.base.volts[i];
        }
    }

    fn edit_info_common(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => {
                let mut ei = EditInfo::text("Output Function", 0.0).with_no_sliders(true);
                ei.text = Some(self.expr_string.clone());
                Some(ei)
            }
            1 => Some(
                EditInfo::text("# of Inputs", self.input_count as f64).with_dimensionless(true),
            ),
            _ => None,
        }
    }

    fn set_edit_value_common(&mut self, n: usize, ei: &EditInfo) {
        if n == 0 {
            self.expr_string = ei.text_value().unwrap_or_default();
            self.parse_expr();
            return;
        }
        if n == 1 {
            if ei.value < 0.0 || ei.value > 8.0 {
                return;
            }
            self.input_count = ei.value as usize;
            self.setup_pins();
            self.alloc_nodes();
            self.set_points();
        }
    }

    fn reset_common(&mut self) {
        for p in self.chip.pins.iter_mut() {
            p.value = false;
            p.curcount = 0.0;
        }
        for i in 0..self.base.volts.len() {
            self.base.volts[i] = 0.0;
        }
        self.chip.last_clock = false;
    }

    fn set_voltage_source_common(&mut self, j: usize, vs: i32) {
        // `ChipElm.setVoltageSource`: the j'th output pin takes the source.
        let mut j = j;
        for p in self.chip.pins.iter_mut() {
            if p.output {
                if j == 0 {
                    p.volt_source = vs;
                    return;
                }
                j -= 1;
            }
        }
    }

    fn set_current_common(&mut self, x: i32, c: f64) {
        for p in self.chip.pins.iter_mut() {
            if p.output && p.volt_source == x {
                p.current = c;
            }
        }
    }

    fn current_into_node_common(&self, n: usize) -> f64 {
        self.chip.pins.get(n).map(|p| p.current).unwrap_or(0.0)
    }
}

impl Elm for VccsElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Vccs
    }
    fn dump_type(&self) -> i32 {
        213
    }

    fn dump(&self) -> String {
        self.dump_with_type(self.dump_type())
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn post_count(&self) -> usize {
        self.input_count + 2
    }

    fn post(&self, n: usize) -> Point {
        self.chip.post(n)
    }

    /// Drawn as a chip, laid out from `(x, y)` at a fixed size.
    fn resizable(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        let bbox = self.chip.set_points(x, y, self.base.flags);
        self.base.bbox = bbox;
    }

    fn stamp(&mut self, st: &mut State) {
        st.stamp_non_linear(self.base.nodes[self.input_count]);
        st.stamp_non_linear(self.base.nodes[self.input_count + 1]);
    }

    fn do_step(&mut self, st: &mut State) {
        self.do_step_common(st);
    }

    fn reset(&mut self) {
        self.reset_common();
    }

    fn set_voltage_source(&mut self, n: usize, v: i32) {
        self.set_voltage_source_common(n, v);
    }

    fn set_current(&mut self, x: i32, c: f64) {
        self.set_current_common(x, c);
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        self.current_into_node_common(n)
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        let (a, b) = (self.input_count, self.input_count + 1);
        (a == n1 && b == n2) || (a == n2 && b == n1)
    }

    fn has_ground_connection(&self, _n1: usize) -> bool {
        false
    }

    fn has_current_output(&self) -> bool {
        true
    }

    fn output_node(&self, n: usize) -> NodeRef {
        if self.input_count + n < self.base.nodes.len() {
            self.base.nodes[self.input_count + n]
        } else {
            0
        }
    }

    fn internal_node_count(&self) -> usize {
        0
    }

    fn voltage_source_count(&self) -> usize {
        0
    }

    fn pin_count(&self) -> usize {
        self.chip.pins.len()
    }

    fn pin_info(&self, i: usize) -> Option<crate::elm::PinInfo> {
        let p = self.chip.pins.get(i)?;
        Some(crate::elm::PinInfo {
            label: p.text.clone(),
            post: p.post,
            output: p.output,
            high: p.value,
            clock: p.clock,
            bubble: p.bubble,
        })
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let volts = self.base.volts.clone();
        let hl = self.needs_highlight(ctx);
        self.chip.draw_chip(d, ctx, &volts, hl);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        self.chip.chip_info("VCCS", &self.base.volts, arr);
        if let Some(i) = arr.iter().position(|s| s.is_empty()) {
            arr[i] = format!(
                "I = {}",
                units::get_current_text(
                    self.chip
                        .pins
                        .get(self.input_count)
                        .map(|p| p.current)
                        .unwrap_or(0.0)
                )
            );
        }
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        self.edit_info_common(n)
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        self.set_edit_value_common(n, ei);
    }

    fn set_broken(&mut self, b: bool) {
        self.broken = b;
    }
}

/// `VCVSElm` — a voltage source whose output follows an expression.
pub struct VcvsElm {
    pub v: VccsElm,
}

impl VcvsElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut v = VccsElm::new(x, y);
        // `VCVSElm.setupPins` gives the pair an output and the names V+/V-.
        v.out_plus_label = "V+".to_string();
        v.out_minus_label = "V-".to_string();
        v.out_plus_is_output = true;
        v.setup_pins();
        v.alloc_nodes();
        // Deliberate: the original assigns the new expression string without
        // re-parsing it, so a freshly dragged-out VCVS still uses the VCCS
        // default `.1*(a-b)` until it is saved and reloaded. Reproduced here so
        // the two implementations agree.
        v.expr_string = "2*(a-b)".to_string();
        VcvsElm { v }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut v = VccsElm::undump(x1, y1, x2, y2, f, toks);
        v.out_plus_label = "V+".to_string();
        v.out_minus_label = "V-".to_string();
        v.out_plus_is_output = true;
        v.setup_pins();
        v.alloc_nodes();
        VcvsElm { v }
    }
}

impl Elm for VcvsElm {
    fn base(&self) -> &Base {
        &self.v.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.v.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Vcvs
    }
    fn dump_type(&self) -> i32 {
        212
    }
    fn dump(&self) -> String {
        // The Java `VCVSElm` inherits `VCCSElm.dump()`, whose `super.dump()`
        // emits the overridden `getDumpType()`.
        self.v.dump_with_type(self.dump_type())
    }
    fn non_linear(&self) -> bool {
        true
    }
    fn post_count(&self) -> usize {
        self.v.input_count + 2
    }
    fn post(&self, n: usize) -> Point {
        self.v.chip.post(n)
    }
    fn voltage_source_count(&self) -> usize {
        1
    }
    fn resizable(&self) -> bool {
        self.v.resizable()
    }

    fn set_points(&mut self) {
        self.v.set_points();
    }
    fn stamp(&mut self, st: &mut State) {
        let vs = self.v.chip.pins[self.v.input_count].volt_source as usize;
        let vn = st.node_count() + vs as i32;
        st.stamp_non_linear(vn);
        st.stamp_voltage_source_dynamic(
            self.v.base.nodes[self.v.input_count + 1],
            self.v.base.nodes[self.v.input_count],
            vs,
        );
    }
    fn do_step(&mut self, st: &mut State) {
        let input_count = self.v.input_count;
        let converge_limit = VccsElm::converge_limit(st);
        for i in 0..input_count {
            if (self.v.base.volts[i] - self.v.last_volts[i]).abs() > converge_limit {
                st.converged = false;
            }
        }
        let vs = self.v.chip.pins[input_count].volt_source as usize;
        let vn = st.node_count() + vs as i32;
        if let Some(expr) = self.v.expr.take() {
            let mut expr = expr;
            for i in 0..input_count {
                self.v.expr_state.values[i] = self.v.base.volts[i];
            }
            self.v.expr_state.t = st.t;
            let v0 = expr.eval(&mut self.v.expr_state);
            if (self.v.base.volts[input_count] - self.v.base.volts[input_count + 1] - v0).abs()
                > v0.abs() * 0.01
                && st.sub_iterations < 100
            {
                st.converged = false;
            }
            let mut rs = v0;
            for i in 0..input_count {
                let mut dv = self.v.base.volts[i] - self.v.last_volts[i];
                if dv.abs() < 1e-6 {
                    dv = 1e-6;
                }
                self.v.expr_state.values[i] = self.v.base.volts[i];
                let v = expr.eval(&mut self.v.expr_state);
                self.v.expr_state.values[i] = self.v.base.volts[i] - dv;
                let v2 = expr.eval(&mut self.v.expr_state);
                let mut dx = (v - v2) / dv;
                if dx.abs() < 1e-6 {
                    dx = VccsElm::sign(dx, 1e-6);
                }
                st.stamp_matrix(vn, self.v.base.nodes[i], -dx);
                rs -= dx * self.v.base.volts[i];
                self.v.expr_state.values[i] = self.v.base.volts[i];
            }
            st.stamp_right_side(vn, rs);
            self.v.expr = Some(expr);
        }
        for i in 0..input_count {
            self.v.last_volts[i] = self.v.base.volts[i];
        }
    }
    fn reset(&mut self) {
        self.v.reset_common();
    }
    fn set_voltage_source(&mut self, n: usize, v: i32) {
        self.v.set_voltage_source_common(n, v);
    }
    fn set_current(&mut self, vn: i32, c: f64) {
        let n = self.v.input_count;
        if self.v.chip.pins[n].volt_source == vn {
            self.v.chip.pins[n].current = c;
            self.v.chip.pins[n + 1].current = -c;
        }
    }
    fn get_current_into_node(&self, n: usize) -> f64 {
        self.v.current_into_node_common(n)
    }
    fn connection(&self, n1: usize, n2: usize) -> bool {
        self.v.connection(n1, n2)
    }
    fn has_ground_connection(&self, _n1: usize) -> bool {
        false
    }
    fn has_current_output(&self) -> bool {
        false
    }
    fn pin_count(&self) -> usize {
        self.v.chip.pins.len()
    }
    fn pin_info(&self, i: usize) -> Option<crate::elm::PinInfo> {
        self.v.pin_info(i)
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.v.draw(d, ctx);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        self.v.chip.chip_info("VCVS", &self.v.base.volts, arr);
    }
    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        self.v.edit_info_common(n)
    }
    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        self.v.set_edit_value_common(n, ei);
    }
    fn set_broken(&mut self, b: bool) {
        self.v.broken = b;
    }
}

// ===========================================================================
// CCVSElm and CCCSElm
// ===========================================================================

/// `CCVSElm.FLAG_SPICE` / `CCCSElm.FLAG_SPICE`.
const CCS_FLAG_SPICE: i32 = 2;

/// Whether the CCVS/CCCS operates in SPICE mode: borrowing an existing
/// `VoltageElm` across each input pair instead of stamping a 0 V sense source
/// of its own.
fn cc_spice_style(flags: i32) -> bool {
    flags & CCS_FLAG_SPICE != 0
}

/// Match each input pair `(nodes[i], nodes[i+1])` against sibling voltage
/// sources (`ce.getNode(1) == nodes[i] && ce.getNode(0) == nodes[i+1]`),
/// matching Java's `CCVSElm.setParentList` / `CCCSElm.setParentList`.
fn cc_find_sense_sources(
    v: &VccsElm,
    pair_count: usize,
    siblings: &[SiblingVoltageSource],
) -> Vec<Option<i32>> {
    let mut found = vec![None; pair_count];
    for i in (0..v.input_count).step_by(2) {
        for svs in siblings {
            if svs.node1 == v.base.nodes[i] && svs.node0 == v.base.nodes[i + 1] {
                found[i / 2] = Some(svs.volt_source);
            }
        }
    }
    found
}

/// Bind each input pair's `volt_source` in SPICE mode from `sense`, or stamp
/// internal 0 V sense sources in standard mode.
fn cc_stamp_inputs(v: &mut VccsElm, spice: bool, sense: &[Option<i32>], st: &mut State) {
    if spice {
        for i in (0..v.input_count).step_by(2) {
            v.chip.pins[i + 1].volt_source = sense.get(i / 2).copied().flatten().unwrap_or(-1);
        }
    } else {
        cc_stamp_sense_sources(v, st);
    }
}

/// Refresh each input pair's current from the solved sibling voltage-source
/// currents in SPICE mode.
fn cc_refresh_spice_currents(v: &mut VccsElm, pair_count: usize, st: &State) {
    for i in 0..pair_count {
        let vs = v.chip.pins[i * 2 + 1].volt_source;
        v.chip.pins[i * 2 + 1].current = if vs >= 0 {
            st.voltage_source_currents
                .get(vs as usize)
                .copied()
                .unwrap_or(0.0)
        } else {
            0.0
        };
    }
}

/// `CCVS/CCCS.setupPins`.
fn cc_setup_pins(
    v: &mut VccsElm,
    plus_label: &str,
    plus_is_output: bool,
    minus_label: &str,
) -> usize {
    v.chip.size_x = 2;
    v.chip.size_y = if v.input_count > 2 {
        v.input_count as i32
    } else {
        2
    };
    let pair_count = v.input_count / 2;
    let mut pins = Vec::with_capacity(v.input_count + 2);
    for i in 0..pair_count {
        pins.push(ChipPin::new(
            (i * 2) as i32,
            SIDE_W,
            &format!("{}+", (b'A' + i as u8) as char),
        ));
        let mut p = ChipPin::new(
            (i * 2 + 1) as i32,
            SIDE_W,
            &format!("{}-", (b'A' + i as u8) as char),
        );
        p.output = true;
        pins.push(p);
    }
    let mut plus = ChipPin::new(0, SIDE_E, plus_label);
    plus.output = plus_is_output;
    pins.push(plus);
    pins.push(ChipPin::new(1, SIDE_E, minus_label));
    v.chip.pins = pins;
    v.expr_state = ExprState::new();
    v.alloc_nodes();
    pair_count
}

/// `CCVS/CCCS.setCurrentExprValue` — `i` stays an alias for the first input's
/// current, for backward compatibility with older expressions.
fn cc_set_current_expr_value(v: &mut VccsElm, pair_count: usize, n: usize, cur: f64) {
    if n == 0 && pair_count < 9 {
        v.expr_state.values[8] = cur;
    }
    v.expr_state.values[n] = cur;
}

/// The 0 V sense source the non-SPICE wiring puts across each input pair.
fn cc_stamp_sense_sources(v: &VccsElm, st: &mut State) {
    for i in (0..v.input_count).step_by(2) {
        let vn1 = v.chip.pins[i + 1].volt_source as usize;
        st.stamp_voltage_source(v.base.nodes[i], v.base.nodes[i + 1], vn1, 0.0);
    }
}

fn cc_save_last_currents(v: &VccsElm, pair_count: usize, last: &mut [f64]) {
    for (i, l) in last.iter_mut().enumerate().take(pair_count) {
        *l = v.chip.pins[i * 2 + 1].current;
    }
}

/// `CCVSElm` — a voltage source controlled by a current.
pub struct CcvsElm {
    pub v: VccsElm,
    pub input_pair_count: usize,
    pub output_vs: i32,
    pub last_currents: Vec<f64>,
    pub sense_volt_sources: Vec<Option<i32>>,
}

impl CcvsElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = CcvsElm {
            v: VccsElm::new(x, y),
            input_pair_count: 1,
            output_vs: 0,
            last_currents: Vec::new(),
            sense_volt_sources: Vec::new(),
        };
        e.v.set_expr("2*a");
        e.v.chip.set_size(2, &mut e.v.base.flags);
        e.input_pair_count = cc_setup_pins(&mut e.v, "V+", true, "V-");
        e.last_currents = vec![0.0; e.input_pair_count];
        e.sense_volt_sources = vec![None; e.input_pair_count];
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = CcvsElm {
            v: VccsElm::undump(x1, y1, x2, y2, f, toks),
            input_pair_count: 0,
            output_vs: 0,
            last_currents: Vec::new(),
            sense_volt_sources: Vec::new(),
        };
        e.input_pair_count = cc_setup_pins(&mut e.v, "V+", true, "V-");
        e.last_currents = vec![0.0; e.input_pair_count];
        e.sense_volt_sources = vec![None; e.input_pair_count];
        e
    }

    pub fn is_spice_style(&self) -> bool {
        cc_spice_style(self.v.base.flags)
    }
}

impl Elm for CcvsElm {
    fn base(&self) -> &Base {
        &self.v.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.v.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Ccvs
    }
    fn dump_type(&self) -> i32 {
        214
    }
    fn dump(&self) -> String {
        // Inherits `VCCSElm.dump()`, which writes the overridden type code.
        self.v.dump_with_type(self.dump_type())
    }
    fn non_linear(&self) -> bool {
        true
    }
    fn post_count(&self) -> usize {
        self.v.input_count + 2
    }
    fn post(&self, n: usize) -> Point {
        self.v.chip.post(n)
    }
    fn voltage_source_count(&self) -> usize {
        if self.is_spice_style() {
            1
        } else {
            1 + self.input_pair_count
        }
    }
    fn resizable(&self) -> bool {
        self.v.resizable()
    }

    fn set_points(&mut self) {
        self.v.set_points();
    }
    fn set_parent_list(&mut self, siblings: &[SiblingVoltageSource]) {
        if !self.is_spice_style() {
            return;
        }
        self.sense_volt_sources = cc_find_sense_sources(&self.v, self.input_pair_count, siblings);
    }
    fn stamp(&mut self, st: &mut State) {
        let spice = self.is_spice_style();
        cc_stamp_inputs(&mut self.v, spice, &self.sense_volt_sources, st);
        let count = self.v.input_count;
        let vn2 = self.v.chip.pins[count].volt_source as usize;
        self.output_vs = vn2 as i32;
        st.stamp_non_linear(vn2 as i32 + st.node_count());
        st.stamp_voltage_source_dynamic(
            self.v.base.nodes[count + 1],
            self.v.base.nodes[count],
            vn2,
        );
    }
    fn do_step(&mut self, st: &mut State) {
        let converge_limit = VccsElm::converge_limit(st) * 0.1;
        if self.is_spice_style() {
            cc_refresh_spice_currents(&mut self.v, self.input_pair_count, st);
        }
        for i in 0..self.input_pair_count {
            let cur = self.v.chip.pins[i * 2 + 1].current;
            if (cur - self.last_currents[i]).abs() > converge_limit {
                st.converged = false;
            }
        }
        let vno = self.output_vs + st.node_count();
        if let Some(expr) = self.v.expr.take() {
            let mut expr = expr;
            for i in 0..self.input_pair_count {
                let cur = self.v.chip.pins[i * 2 + 1].current;
                cc_set_current_expr_value(&mut self.v, self.input_pair_count, i, cur);
            }
            self.v.expr_state.t = st.t;
            let v0 = expr.eval(&mut self.v.expr_state);
            let mut rs = v0;
            for i in 0..self.input_pair_count {
                let vs = self.v.chip.pins[i * 2 + 1].volt_source;
                if vs < 0 {
                    continue;
                }
                let cur = self.v.chip.pins[i * 2 + 1].current;
                let mut dv = cur - self.last_currents[i];
                let vni = vs + st.node_count();
                if dv.abs() < 1e-6 {
                    dv = 1e-6;
                }
                cc_set_current_expr_value(&mut self.v, self.input_pair_count, i, cur);
                let v = expr.eval(&mut self.v.expr_state);
                cc_set_current_expr_value(&mut self.v, self.input_pair_count, i, cur - dv);
                let v2 = expr.eval(&mut self.v.expr_state);
                let mut dx = (v - v2) / dv;
                if dx.abs() < 1e-6 {
                    dx = VccsElm::sign(dx, 1e-6);
                }
                st.stamp_matrix(vno, vni, -dx);
                rs -= dx * cur;
                cc_set_current_expr_value(&mut self.v, self.input_pair_count, i, cur);
            }
            st.stamp_right_side(vno, rs);
            self.v.expr = Some(expr);
        }
        cc_save_last_currents(&self.v, self.input_pair_count, &mut self.last_currents);
    }
    fn reset(&mut self) {
        self.v.reset_common();
        self.last_currents = vec![0.0; self.input_pair_count];
    }
    fn set_voltage_source(&mut self, j: usize, vs: i32) {
        if self.is_spice_style() {
            let count = self.v.input_count;
            self.v.chip.pins[count].volt_source = vs;
        } else {
            self.v.set_voltage_source_common(j, vs);
        }
    }
    fn set_current(&mut self, vn: i32, c: f64) {
        if !self.is_spice_style() {
            for k in (0..self.v.input_count).step_by(2) {
                if self.v.chip.pins[k + 1].volt_source == vn {
                    self.v.chip.pins[k].current = -c;
                    self.v.chip.pins[k + 1].current = c;
                    return;
                }
            }
        }
        let out = self.v.input_count;
        if self.v.chip.pins[out].volt_source == vn {
            self.v.chip.pins[out].current = c;
            self.v.chip.pins[out + 1].current = -c;
        }
    }
    fn get_current_into_node(&self, n: usize) -> f64 {
        self.v.current_into_node_common(n)
    }
    fn connection(&self, n1: usize, n2: usize) -> bool {
        n1 / 2 == n2 / 2
    }
    fn has_ground_connection(&self, _n1: usize) -> bool {
        false
    }
    fn has_current_output(&self) -> bool {
        false
    }
    fn pin_count(&self) -> usize {
        self.v.chip.pins.len()
    }
    fn pin_info(&self, i: usize) -> Option<crate::elm::PinInfo> {
        self.v.pin_info(i)
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.v.draw(d, ctx);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        self.v.chip.chip_info("CCVS", &self.v.base.volts, arr);
    }
    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        self.v.edit_info_common(n)
    }
    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 1 {
            // The input count must stay even.
            if ei.value < 0.0 || ei.value > 8.0 || (ei.value as i32) % 2 == 1 {
                return;
            }
            self.v.input_count = ei.value as usize;
            self.input_pair_count = cc_setup_pins(&mut self.v, "V+", true, "V-");
            self.last_currents = vec![0.0; self.input_pair_count];
            self.sense_volt_sources = vec![None; self.input_pair_count];
            self.v.set_points();
            return;
        }
        self.v.set_edit_value_common(n, ei);
    }
    fn set_broken(&mut self, b: bool) {
        self.v.broken = b;
    }
}

/// `CCCSElm` — a current source controlled by a current.
pub struct CccsElm {
    pub v: VccsElm,
    pub input_pair_count: usize,
    pub last_currents: Vec<f64>,
    pub sense_volt_sources: Vec<Option<i32>>,
}

impl CccsElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = CccsElm {
            v: VccsElm::new(x, y),
            input_pair_count: 1,
            last_currents: Vec::new(),
            sense_volt_sources: Vec::new(),
        };
        e.v.set_expr("2*a");
        e.v.chip.set_size(2, &mut e.v.base.flags);
        e.input_pair_count = cc_setup_pins(&mut e.v, "O+", true, "O-");
        e.last_currents = vec![0.0; e.input_pair_count];
        e.sense_volt_sources = vec![None; e.input_pair_count];
        e
    }

    /// The optocoupler's transfer curve is a polynomial in the input current;
    /// it is built here rather than through the model string.
    pub fn new_with_expr(x: i32, y: i32, expr: &str) -> Self {
        let mut e = CccsElm::new(x, y);
        e.v.set_expr(expr);
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = CccsElm {
            v: VccsElm::undump(x1, y1, x2, y2, f, toks),
            input_pair_count: 0,
            last_currents: Vec::new(),
            sense_volt_sources: Vec::new(),
        };
        e.input_pair_count = cc_setup_pins(&mut e.v, "O+", true, "O-");
        e.last_currents = vec![0.0; e.input_pair_count];
        e.sense_volt_sources = vec![None; e.input_pair_count];
        e
    }

    pub fn is_spice_style(&self) -> bool {
        cc_spice_style(self.v.base.flags)
    }
}

impl Elm for CccsElm {
    fn base(&self) -> &Base {
        &self.v.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.v.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Cccs
    }
    fn dump_type(&self) -> i32 {
        215
    }
    fn dump(&self) -> String {
        // Inherits `VCCSElm.dump()`, which writes the overridden type code.
        self.v.dump_with_type(self.dump_type())
    }
    fn non_linear(&self) -> bool {
        true
    }
    fn post_count(&self) -> usize {
        self.v.input_count + 2
    }
    fn post(&self, n: usize) -> Point {
        self.v.chip.post(n)
    }
    fn voltage_source_count(&self) -> usize {
        if self.is_spice_style() {
            0
        } else {
            self.input_pair_count
        }
    }
    fn resizable(&self) -> bool {
        self.v.resizable()
    }

    fn set_points(&mut self) {
        self.v.set_points();
    }
    fn set_parent_list(&mut self, siblings: &[SiblingVoltageSource]) {
        if !self.is_spice_style() {
            return;
        }
        self.sense_volt_sources = cc_find_sense_sources(&self.v, self.input_pair_count, siblings);
    }
    fn stamp(&mut self, st: &mut State) {
        let spice = self.is_spice_style();
        cc_stamp_inputs(&mut self.v, spice, &self.sense_volt_sources, st);
        let count = self.v.input_count;
        st.stamp_non_linear(self.v.base.nodes[count]);
        st.stamp_non_linear(self.v.base.nodes[count + 1]);
    }
    fn do_step(&mut self, st: &mut State) {
        let count = self.v.input_count;
        if self.v.broken {
            self.v.chip.pins[count].current = 0.0;
            self.v.chip.pins[count + 1].current = 0.0;
            st.stamp_resistor(self.v.base.nodes[count], self.v.base.nodes[count + 1], 1e8);
            return;
        }
        let converge_limit = VccsElm::converge_limit(st) * 0.1;
        if self.is_spice_style() {
            cc_refresh_spice_currents(&mut self.v, self.input_pair_count, st);
        }
        for i in 0..self.input_pair_count {
            let cur = self.v.chip.pins[i * 2 + 1].current;
            if (cur - self.last_currents[i]).abs() > converge_limit {
                st.converged = false;
            }
        }
        if let Some(expr) = self.v.expr.take() {
            let mut expr = expr;
            for i in 0..self.input_pair_count {
                let cur = self.v.chip.pins[i * 2 + 1].current;
                cc_set_current_expr_value(&mut self.v, self.input_pair_count, i, cur);
            }
            self.v.expr_state.t = st.t;
            let v0 = expr.eval(&mut self.v.expr_state);
            let mut rs = v0;
            self.v.chip.pins[count].current = v0;
            self.v.chip.pins[count + 1].current = -v0;
            for i in 0..self.input_pair_count {
                let vs = self.v.chip.pins[i * 2 + 1].volt_source;
                if vs < 0 {
                    continue;
                }
                let cur = self.v.chip.pins[i * 2 + 1].current;
                let mut dv = cur - self.last_currents[i];
                if dv.abs() < 1e-6 {
                    dv = 1e-6;
                }
                cc_set_current_expr_value(&mut self.v, self.input_pair_count, i, cur);
                let v = expr.eval(&mut self.v.expr_state);
                cc_set_current_expr_value(&mut self.v, self.input_pair_count, i, cur - dv);
                let v2 = expr.eval(&mut self.v.expr_state);
                let mut dx = (v - v2) / dv;
                if dx.abs() < 1e-6 {
                    dx = VccsElm::sign(dx, 1e-6);
                }
                st.stamp_cccs(
                    self.v.base.nodes[count + 1],
                    self.v.base.nodes[count],
                    vs as usize,
                    dx,
                );
                rs -= dx * cur;
                cc_set_current_expr_value(&mut self.v, self.input_pair_count, i, cur);
            }
            st.stamp_current_source(self.v.base.nodes[count + 1], self.v.base.nodes[count], rs);
            self.v.expr = Some(expr);
        }
        cc_save_last_currents(&self.v, self.input_pair_count, &mut self.last_currents);
    }
    fn reset(&mut self) {
        self.v.reset_common();
        self.last_currents = vec![0.0; self.input_pair_count];
    }
    fn set_voltage_source(&mut self, j: usize, vs: i32) {
        if self.is_spice_style() {
            let count = self.v.input_count;
            self.v.chip.pins[count].volt_source = vs;
        } else {
            self.v.set_voltage_source_common(j, vs);
        }
    }
    fn set_current(&mut self, vn: i32, c: f64) {
        for i in (0..self.v.input_count).step_by(2) {
            if self.v.chip.pins[i + 1].volt_source == vn {
                self.v.chip.pins[i].current = -c;
                self.v.chip.pins[i + 1].current = c;
                return;
            }
        }
    }
    fn get_current_into_node(&self, n: usize) -> f64 {
        self.v.current_into_node_common(n)
    }
    fn connection(&self, n1: usize, n2: usize) -> bool {
        n1 / 2 == n2 / 2
    }
    fn has_ground_connection(&self, _n1: usize) -> bool {
        false
    }
    fn has_current_output(&self) -> bool {
        true
    }
    fn output_node(&self, n: usize) -> NodeRef {
        if self.v.input_count + n < self.v.base.nodes.len() {
            self.v.base.nodes[self.v.input_count + n]
        } else {
            0
        }
    }
    fn pin_count(&self) -> usize {
        self.v.chip.pins.len()
    }
    fn pin_info(&self, i: usize) -> Option<crate::elm::PinInfo> {
        self.v.pin_info(i)
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.v.draw(d, ctx);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        self.v.chip.chip_info("CCCS", &self.v.base.volts, arr);
    }
    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        self.v.edit_info_common(n)
    }
    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 1 {
            if ei.value < 0.0 || ei.value > 8.0 || (ei.value as i32) % 2 == 1 {
                return;
            }
            self.v.input_count = ei.value as usize;
            self.input_pair_count = cc_setup_pins(&mut self.v, "O+", true, "O-");
            self.last_currents = vec![0.0; self.input_pair_count];
            self.sense_volt_sources = vec![None; self.input_pair_count];
            self.v.set_points();
            return;
        }
        self.v.set_edit_value_common(n, ei);
    }
    fn set_broken(&mut self, b: bool) {
        self.v.broken = b;
    }
}

// ===========================================================================
// CC2Elm
// ===========================================================================

/// `CC2Elm` — a second-generation current conveyor.
pub struct Cc2Elm {
    pub base: Base,
    pub chip: ChipBase,
    pub gain: f64,
}

impl Cc2Elm {
    pub fn new(x: i32, y: i32, gain: f64) -> Self {
        let mut e = Cc2Elm {
            base: Base::at(x, y),
            chip: ChipBase::new(),
            gain,
        };
        e.base.no_diagonal = true;
        e.chip.set_size(2, &mut e.base.flags);
        e.setup_pins();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut e = Cc2Elm {
            base: Base::at_points(x1, y1, x2, y2, f),
            chip: ChipBase::new(),
            gain: 1.0,
        };
        e.base.no_diagonal = true;
        e.chip.set_size(
            if f & CHIP_FLAG_SMALL != 0 { 1 } else { 2 },
            &mut e.base.flags,
        );
        e.gain = toks.next_f64().unwrap_or(1.0);
        e.setup_pins();
        e
    }

    pub fn setup_pins(&mut self) {
        self.chip.size_x = 2;
        self.chip.size_y = 3;
        let mut x = ChipPin::new(0, SIDE_W, "X");
        x.output = true;
        self.chip.pins = vec![
            x,
            ChipPin::new(2, SIDE_W, "Y"),
            ChipPin::new(1, SIDE_E, "Z"),
        ];
    }

    fn post_count(&self) -> usize {
        3
    }
}

impl Elm for Cc2Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Cc2
    }
    fn dump_type(&self) -> i32 {
        179
    }

    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.gain)
    }

    fn post_count(&self) -> usize {
        self.post_count()
    }

    fn post(&self, n: usize) -> Point {
        self.chip.post(n)
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    /// Drawn as a chip, laid out from `(x, y)` at a fixed size.
    fn resizable(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.bbox = self.chip.set_points(x, y, self.base.flags);
    }

    fn stamp(&mut self, st: &mut State) {
        // X follows Y, and Z sources `gain` times the current into X.
        let vs = self.chip.pins[0].volt_source as usize;
        st.stamp_voltage_source_dynamic(0, self.base.nodes[0], vs);
        st.stamp_vcvs(0, self.base.nodes[1], 1.0, vs);
        st.stamp_cccs(0, self.base.nodes[2], vs, self.gain);
    }

    fn reset(&mut self) {
        for p in self.chip.pins.iter_mut() {
            p.value = false;
            p.curcount = 0.0;
        }
        for i in 0..self.base.volts.len() {
            self.base.volts[i] = 0.0;
        }
        self.chip.last_clock = false;
    }

    fn set_voltage_source(&mut self, j: usize, vs: i32) {
        let mut j = j;
        for p in self.chip.pins.iter_mut() {
            if p.output {
                if j == 0 {
                    p.volt_source = vs;
                    return;
                }
                j -= 1;
            }
        }
    }

    fn set_current(&mut self, x: i32, c: f64) {
        for p in self.chip.pins.iter_mut() {
            if p.output && p.volt_source == x {
                p.current = c;
            }
        }
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        self.chip.pins.get(n).map(|p| p.current).unwrap_or(0.0)
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n1: usize) -> bool {
        self.chip.pins.get(n1).map(|p| p.output).unwrap_or(false)
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.chip.pins[2].current = self.chip.pins[0].current * self.gain;
        let volts = self.base.volts.clone();
        let hl = self.needs_highlight(ctx);
        self.chip.draw_chip(d, ctx, &volts, hl);
        self.base.bbox = {
            let (x, y) = (self.base.x, self.base.y);
            self.chip.set_points(x, y, self.base.flags)
        };
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = if self.gain == 1.0 { "CCII+" } else { "CCII-" }.to_string();
        arr[1] = format!("X,Y = {}", units::get_voltage_text(self.base.volts[0]));
        arr[2] = format!("Z = {}", units::get_voltage_text(self.base.volts[2]));
        arr[3] = format!(
            "I = {}",
            units::get_current_text(self.chip.pins.first().map(|p| p.current).unwrap_or(0.0))
        );
    }

    fn pin_count(&self) -> usize {
        3
    }

    fn pin_info(&self, i: usize) -> Option<crate::elm::PinInfo> {
        let p = self.chip.pins.get(i)?;
        Some(crate::elm::PinInfo {
            label: p.text.clone(),
            post: p.post,
            output: p.output,
            high: p.value,
            clock: p.clock,
            bubble: p.bubble,
        })
    }

    fn edit_info(&self, _n: usize) -> Option<EditInfo> {
        None
    }

    fn internal_node_count(&self) -> usize {
        0
    }
}

/// `CC2NegElm` — the CCII− variant. It dumps as `179` like its parent, so a
/// reloaded element is always a [`Cc2Elm`]; this class exists for the GUI menu.
pub struct Cc2NegElm {
    pub c: Cc2Elm,
}

impl Cc2NegElm {
    pub fn new(x: i32, y: i32) -> Self {
        Cc2NegElm {
            c: Cc2Elm::new(x, y, -1.0),
        }
    }
}

impl Elm for Cc2NegElm {
    fn base(&self) -> &Base {
        &self.c.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.c.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Cc2Neg
    }
    fn dump_type(&self) -> i32 {
        179
    }
    fn dump(&self) -> String {
        self.c.dump()
    }
    fn post_count(&self) -> usize {
        3
    }
    fn post(&self, n: usize) -> Point {
        self.c.chip.post(n)
    }
    fn voltage_source_count(&self) -> usize {
        1
    }
    fn resizable(&self) -> bool {
        self.c.resizable()
    }

    fn set_points(&mut self) {
        self.c.set_points();
    }
    fn stamp(&mut self, st: &mut State) {
        self.c.stamp(st);
    }
    fn reset(&mut self) {
        self.c.reset();
    }
    fn set_voltage_source(&mut self, j: usize, vs: i32) {
        self.c.set_voltage_source(j, vs);
    }
    fn set_current(&mut self, x: i32, c: f64) {
        self.c.set_current(x, c);
    }
    fn get_current_into_node(&self, n: usize) -> f64 {
        self.c.get_current_into_node(n)
    }
    fn connection(&self, n1: usize, n2: usize) -> bool {
        self.c.connection(n1, n2)
    }
    fn has_ground_connection(&self, n1: usize) -> bool {
        self.c.has_ground_connection(n1)
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        self.c.draw(d, ctx);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        self.c.get_info(arr);
    }
    fn pin_count(&self) -> usize {
        3
    }
    fn pin_info(&self, i: usize) -> Option<crate::elm::PinInfo> {
        self.c.pin_info(i)
    }
    fn internal_node_count(&self) -> usize {
        0
    }
}

// ===========================================================================
// Concrete composites
// ===========================================================================

/// Read a numeric field out of a child's own save line.
///
/// `OpAmpRealElm.dump()` records the internal capacitor's stored voltage, which
/// the capacitor has no edit row for and `dyn Elm` cannot be downcast to reach.
/// The field is read back from the child's dump, which is the same channel the
/// file format uses, so it stays correct by construction.
fn child_dump_field(e: &dyn Elm, idx: usize) -> f64 {
    e.dump()
        .split_whitespace()
        .nth(idx)
        .and_then(|t| t.parse::<f64>().ok())
        .unwrap_or(0.0)
}

// --- ComparatorElm ---------------------------------------------------------

/// `ComparatorElm`. An open-collector comparator: the output pulls to ground
/// through an analog switch when the op-amp's `+` input wins, which the model
/// wires to the **−** post.
const COMPARATOR_MODEL: &str = "OpAmpElm 1 2 3\rAnalogSwitchElm 4 5 3\rGroundElm 5";
const COMPARATOR_NODES: [i32; 3] = [2, 1, 4];
/// `ComparatorElm.FLAG_SMALL`.
pub const COMPARATOR_FLAG_SMALL: i32 = 2;

pub struct ComparatorElm {
    pub comp: CompositeElm,
    pub opsize: i32,
    pub opheight: i32,
    pub opwidth: i32,
    pub in1p: [Point; 2],
    pub in2p: [Point; 2],
    pub textp: [Point; 3],
    pub triangle: Polygon,
}

impl CompositeExtras for ComparatorElm {}

impl ComparatorElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore, grid_size: i32) -> Self {
        let mut e = ComparatorElm {
            comp: CompositeElm::new(x, y),
            opsize: 2,
            opheight: 16,
            opwidth: 26,
            in1p: [Point::new(0, 0); 2],
            in2p: [Point::new(0, 0); 2],
            textp: [Point::new(0, 0); 3],
            triangle: Polygon::new(),
        };
        e.comp.base.no_diagonal = true;
        e.comp
            .load_composite(None, COMPARATOR_MODEL, &COMPARATOR_NODES, models, grid_size);
        e.comp
            .base
            .alloc(e.comp.post_count() + e.comp.internal_node_count());
        e.set_size(if grid_size == 8 { 1 } else { 2 });
        e
    }

    #[allow(clippy::too_many_arguments)] // one argument per original parameter
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
        grid_size: i32,
    ) -> Self {
        let mut e = ComparatorElm {
            comp: CompositeElm::from_dump(x1, y1, x2, y2, f),
            opsize: 2,
            opheight: 16,
            opwidth: 26,
            in1p: [Point::new(0, 0); 2],
            in2p: [Point::new(0, 0); 2],
            textp: [Point::new(0, 0); 3],
            triangle: Polygon::new(),
        };
        e.comp.base.no_diagonal = true;
        e.comp.load_composite(
            Some(toks),
            COMPARATOR_MODEL,
            &COMPARATOR_NODES,
            models,
            grid_size,
        );
        e.comp
            .base
            .alloc(e.comp.post_count() + e.comp.internal_node_count());
        e.set_size(if f & COMPARATOR_FLAG_SMALL != 0 { 1 } else { 2 });
        e
    }

    pub fn set_size(&mut self, s: i32) {
        self.opsize = s;
        self.opheight = 8 * s;
        self.opwidth = 13 * s;
        self.comp.base.flags = (self.comp.base.flags & !COMPARATOR_FLAG_SMALL)
            | if s == 1 { COMPARATOR_FLAG_SMALL } else { 0 };
    }
}

impl_composite!(ComparatorElm, ElmKind::Comparator, 401, '\0', {
    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }
    fn dump(&self) -> String {
        format!("{}{}", self.dump_base(), self.comp.dump_elements())
    }
    fn set_points(&mut self) {
        self.base_set_points();
        let mut ww = self.opwidth;
        if ww as f64 > self.comp.base.dn / 2.0 {
            ww = (self.comp.base.dn / 2.0) as i32;
        }
        self.calc_leads(ww * 2);
        let hs = self.opheight * self.comp.base.dsign;
        let (lead1, lead2, point1, point2) = (
            self.comp.base.lead1,
            self.comp.base.lead2,
            self.comp.base.point1,
            self.comp.base.point2,
        );
        let (a0, b0) = interp_point2(point1, point2, 0.0, hs as f64);
        self.in1p[0] = a0;
        self.in2p[0] = b0;
        let (a1, b1) = interp_point2(lead1, lead2, 0.0, hs as f64);
        self.in1p[1] = a1;
        self.in2p[1] = b1;
        let (t0, t1) = interp_point2(lead1, lead2, 0.2, hs as f64);
        self.textp[0] = t0;
        self.textp[1] = t1;
        self.textp[2] = interp_point(lead1, lead2, 0.5);
        let (p0, p1) = interp_point2(lead1, lead2, 0.0, (hs * 2) as f64);
        self.triangle = Polygon::new();
        for p in [p0, p1, lead2] {
            self.triangle.add_point(p.x, p.y);
        }
        self.comp.set_post(0, self.in1p[0]);
        self.comp.set_post(1, self.in2p[0]);
        self.comp.set_post(2, point2);
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let opheight = self.opheight;
        let (point1, point2, lead2) = (
            self.comp.base.point1,
            self.comp.base.point2,
            self.comp.base.lead2,
        );
        self.set_bbox_pts(point1, point2, (opheight * 2) as f64);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.comp.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, self.in1p[0], self.in1p[1]);
        let c = ctx.voltage_color(self.comp.base.volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, self.in2p[0], self.in2p[1]);
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        if let Some(pc) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&pc);
        }
        draw_thick_polygon(d, &self.triangle.xpoints, &self.triangle.ypoints);
        let (size, bold) = ctx.s.units_font;
        d.set_font(size, bold);
        draw_centered_text(d, "-", self.textp[0].x, self.textp[0].y - 2);
        draw_centered_text(d, "+", self.textp[1].x, self.textp[1].y);
        draw_centered_text(d, "\u{2265}?", self.textp[2].x, self.textp[2].y);
        let c = ctx.voltage_color(self.comp.base.volts[2], hl);
        d.set_color(&c);
        draw_thick_line(d, lead2, point2);
        let cc = crate::elm::dot_count_add(
            -self.get_current_into_node(2),
            self.comp.base.curcount,
            ctx.s,
        );
        self.comp.base.curcount = cc;
        self.draw_dots_range(d, ctx, point2, lead2, cc);
        self.draw_posts(d, ctx);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "Comparator".to_string();
        arr[1] = format!("V+ = {}", units::get_voltage_text(self.comp.base.volts[1]));
        arr[2] = format!("V- = {}", units::get_voltage_text(self.comp.base.volts[0]));
    }
});

// --- OTAElm ---------------------------------------------------------------

const OTA_MODEL: &str = "RailElm 4\rRailElm 10\rNTransistorElm 1 2 3\rNTransistorElm 3 1 4\rNTransistorElm 3 3 4\rNTransistorElm 5 6 2\rNTransistorElm 7 8 2\rPTransistorElm 9 6 10\rPTransistorElm 9 9 10\rPTransistorElm 6 12 9\rPTransistorElm 11 8 10\rPTransistorElm 11 11 10\rPTransistorElm 8 13 11\rNTransistorElm 14 14 4\rNTransistorElm 14 12 4\rNTransistorElm 12 13 14\rNTransistorElm 15 15 5\rNTransistorElm 15 15 7";
const OTA_NODES: [i32; 5] = [7, 5, 15, 1, 13];

/// `OTAElm` — the LM13700-style operational transconductance amplifier.
pub struct OtaElm {
    pub comp: CompositeElm,
    pub opheight: i32,
    pub opwidth: i32,
    pub circ_diam: i32,
    pub circ_overlap: i32,
    pub in1p: [Point; 2],
    pub in2p: [Point; 2],
    pub in3p: [Point; 2],
    pub in4p: [Point; 2],
    pub textp: [Point; 2],
    pub bar1: [Point; 2],
    pub bar2: [Point; 2],
    pub circ_cent: [Point; 2],
    pub point2bis: Point,
    pub triangle: Polygon,
    pub arrow_poly1: Polygon,
    pub arrow_poly2: Polygon,
    pub cur_count: [f64; 4],
    pub pos_volt: f64,
    pub neg_volt: f64,
}

impl CompositeExtras for OtaElm {
    fn post_reset(&mut self) {
        self.cur_count = [0.0; 4];
    }
}

impl OtaElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore, grid_size: i32) -> Self {
        let mut e = OtaElm::blank(x, y);
        e.comp.base.no_diagonal = true;
        e.comp
            .load_composite(None, OTA_MODEL, &OTA_NODES, models, grid_size);
        // `initOTA`: the two rail children carry the supply voltages.
        let (neg, pos) = (e.neg_volt, e.pos_volt);
        e.set_rail_voltages(neg, pos);
        e.comp
            .base
            .alloc(e.comp.post_count() + e.comp.internal_node_count());
        e
    }

    #[allow(clippy::too_many_arguments)] // one argument per original parameter
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
        grid_size: i32,
    ) -> Self {
        let mut e = OtaElm::blank(x1, y1);
        e.comp = CompositeElm::from_dump(x1, y1, x2, y2, f);
        e.comp.base.no_diagonal = true;
        e.comp
            .load_composite(Some(toks), OTA_MODEL, &OTA_NODES, models, grid_size);
        // The supply voltages survive in the rail children's own dumps.
        if let Some(child) = e.comp.comp_elm_list.first() {
            e.neg_volt = child_param(child.as_ref(), 0).unwrap_or(-9.0);
        }
        if let Some(child) = e.comp.comp_elm_list.get(1) {
            e.pos_volt = child_param(child.as_ref(), 0).unwrap_or(9.0);
        }
        e.comp
            .base
            .alloc(e.comp.post_count() + e.comp.internal_node_count());
        e
    }

    fn blank(x: i32, y: i32) -> Self {
        OtaElm {
            comp: CompositeElm::new(x, y),
            opheight: 32,
            opwidth: 32,
            circ_diam: 19,
            circ_overlap: 8,
            in1p: [Point::new(0, 0); 2],
            in2p: [Point::new(0, 0); 2],
            in3p: [Point::new(0, 0); 2],
            in4p: [Point::new(0, 0); 2],
            textp: [Point::new(0, 0); 2],
            bar1: [Point::new(0, 0); 2],
            bar2: [Point::new(0, 0); 2],
            circ_cent: [Point::new(0, 0); 2],
            point2bis: Point::new(0, 0),
            triangle: Polygon::new(),
            arrow_poly1: Polygon::new(),
            arrow_poly2: Polygon::new(),
            cur_count: [0.0; 4],
            pos_volt: 9.0,
            neg_volt: -9.0,
        }
    }

    /// `initOTA()`.
    pub fn set_rail_voltages(&mut self, neg: f64, pos: f64) {
        if let Some(child) = self.comp.comp_elm_list.get_mut(0) {
            set_child_param(child.as_mut(), 0, neg);
        }
        if let Some(child) = self.comp.comp_elm_list.get_mut(1) {
            set_child_param(child.as_mut(), 0, pos);
        }
    }
}

impl_composite!(OtaElm, ElmKind::Ota, 402, '\0', {
    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }
    fn dump(&self) -> String {
        format!("{}{}", self.dump_base(), self.comp.dump_elements())
    }
    fn set_points(&mut self) {
        self.base_set_points();
        let ww = self.opwidth;
        let wtot = (ww * 2 + 2 * self.circ_diam - self.circ_overlap) as f64;
        let (point1, point2) = (self.comp.base.point1, self.comp.base.point2);
        if self.comp.base.dn > wtot {
            self.comp.base.lead1 = interp_point(point1, point2, 1.0 - wtot / self.comp.base.dn);
            self.comp.base.lead2 = point2;
            self.point2bis = point2;
        } else {
            self.comp.base.lead1 = point1;
            self.comp.base.lead2 = interp_point(point1, point2, wtot / self.comp.base.dn);
            self.point2bis = self.comp.base.lead2;
        }
        let hs = (self.opheight * self.comp.base.dsign) as f64;
        let (lead1, lead2) = (self.comp.base.lead1, self.comp.base.lead2);
        let (a0, b0) = interp_point2(point1, self.point2bis, 0.0, hs);
        self.in1p[0] = a0;
        self.in2p[0] = b0;
        let (a1, b1) = interp_point2(lead1, lead2, 0.0, hs);
        self.in1p[1] = a1;
        self.in2p[1] = b1;
        let (t0, t1) = interp_point2(lead1, lead2, 0.1, hs);
        self.textp[0] = t0;
        self.textp[1] = t1;
        self.in3p[0] = point1;
        self.in3p[1] = lead1;
        self.in4p[0] = interp_point_offset(lead1, lead2, 1.0 - 16.0 / wtot, 32.0);
        self.in4p[1] = interp_point_offset(lead1, lead2, 1.0 - 16.0 / wtot, 8.0);
        let (p0, p1) = interp_point2(lead1, lead2, 0.0, 3.0 * hs / 2.0);
        let p2 = interp_point_offset(lead1, lead2, (2.0 * ww as f64) / wtot, 0.0);
        self.triangle = Polygon::new();
        for p in [p0, p1, p2] {
            self.triangle.add_point(p.x, p.y);
        }
        self.circ_cent[0] = interp_point_offset(
            lead1,
            lead2,
            1.0 - (self.circ_diam as f64 / (2.0 * wtot)),
            0.0,
        );
        self.circ_cent[1] = interp_point_offset(
            lead1,
            lead2,
            1.0 - (3.0 * self.circ_diam as f64 / 2.0 - self.circ_overlap as f64) / wtot,
            0.0,
        );
        let d1 = interp_point(self.in3p[1], self.in1p[1], 0.3333);
        let d2 = interp_point(self.in3p[1], self.in1p[1], 0.6666);
        self.arrow_poly1 = self.calc_arrow(d1, d2, 8.0, 4.0);
        let (b0, b1) = interp_point2(d1, d2, 1.0, 4.0);
        self.bar1[0] = b0;
        self.bar1[1] = b1;
        let d1 = interp_point(self.in3p[1], self.in2p[1], 0.3333);
        let d2 = interp_point(self.in3p[1], self.in2p[1], 0.6666);
        self.arrow_poly2 = self.calc_arrow(d1, d2, 8.0, 4.0);
        let (b0, b1) = interp_point2(d1, d2, 1.0, 4.0);
        self.bar2[0] = b0;
        self.bar2[1] = b1;
        self.comp.set_post(0, self.in1p[0]);
        self.comp.set_post(1, self.in2p[0]);
        self.comp.set_post(2, self.in3p[0]);
        self.comp.set_post(3, self.in4p[0]);
        self.comp.set_post(4, self.point2bis);
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2) = (self.comp.base.point1, self.comp.base.point2);
        self.set_bbox_pts(point1, point2, (3 * self.opheight / 2) as f64);
        let hl = self.needs_highlight(ctx);
        for i in 0..4 {
            let c = ctx.voltage_color(self.comp.base.volts[i], hl);
            d.set_color(&c);
            let (a, b) = match i {
                0 => (self.in1p[0], self.in1p[1]),
                1 => (self.in2p[0], self.in2p[1]),
                2 => (self.in3p[0], self.in3p[1]),
                _ => (self.in4p[0], self.in4p[1]),
            };
            draw_thick_line(d, a, b);
        }
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        if let Some(pc) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&pc);
        }
        draw_thick_polygon(d, &self.triangle.xpoints, &self.triangle.ypoints);
        d.fill_polygon(&self.arrow_poly1.xpoints, &self.arrow_poly1.ypoints);
        d.fill_polygon(&self.arrow_poly2.xpoints, &self.arrow_poly2.ypoints);
        draw_thick_line(d, self.bar1[0], self.bar1[1]);
        draw_thick_line(d, self.bar2[0], self.bar2[1]);
        draw_thick_circle(
            d,
            self.circ_cent[0].x as f64,
            self.circ_cent[0].y as f64,
            (self.circ_diam / 2) as f64,
        );
        draw_thick_circle(
            d,
            self.circ_cent[1].x as f64,
            self.circ_cent[1].y as f64,
            (self.circ_diam / 2) as f64,
        );
        let (size, bold) = ctx.s.units_font;
        d.set_font(size, bold);
        draw_centered_text(d, "+", self.textp[0].x, self.textp[0].y - 2);
        draw_centered_text(d, "-", self.textp[1].x, self.textp[1].y);
        // Four independent dot phases, one per input lead.
        let leads = [
            (self.in1p[0], self.in1p[1]),
            (self.in2p[0], self.in2p[1]),
            (self.in3p[0], self.in3p[1]),
            (self.in4p[0], self.in4p[1]),
        ];
        for (i, (a, b)) in leads.iter().enumerate() {
            let cur = -self.get_current_into_node(i);
            self.cur_count[i] = crate::elm::dot_count_add(cur, self.cur_count[i], ctx.s);
            self.draw_dots_range(d, ctx, *a, *b, self.cur_count[i]);
        }
        self.draw_posts(d, ctx);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "OTA (LM13700 style)".to_string();
        arr[1] = format!(
            "Iabc = {}",
            units::get_current_text(-self.get_current_into_node(3))
        );
        arr[2] = format!(
            "V+ - V- = {}",
            units::get_voltage_text(self.comp.base.volts[0] - self.comp.base.volts[1])
        );
    }
    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::text(
                "Positive Supply Voltage (5-20V)",
                self.pos_volt,
            )),
            1 => Some(EditInfo::text("Negative Supply Voltage (V)", self.neg_volt)),
            _ => None,
        }
    }
    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 {
            self.pos_volt = ei.value;
        }
        if n == 1 {
            self.neg_volt = ei.value;
        }
        self.set_rail_voltages(self.neg_volt, self.pos_volt);
    }
});

// --- OpAmpRealElm ---------------------------------------------------------

/// `OpAmpRealElm.MODEL_741` / `MODEL_324`.
const MODEL_741: i32 = 0;
const MODEL_324: i32 = 1;
/// `OpAmpRealElm.FLAG_SWAP`.
const OPAMP_REAL_FLAG_SWAP: i32 = 2;
/// `OpAmpRealElm.defaultCurrentLimit`.
const DEFAULT_CURRENT_LIMIT: f64 = 0.0231;
/// `OpAmpRealElm.model741resistances`.
const MODEL741_RESISTANCES: [f64; 11] = [
    50.0, 25.0, 1e3, 50e3, 1e3, 5e3, 50e3, 50.0, 39e3, 7500.0, 4500.0,
];

/// The 741 model's children, in `model741String` order: `(post nodes, kind)`.
///
/// The Java version loads the same list from a string and then reaches back into
/// it with casts to set the capacitor, the eleven resistors and two betas. The
/// port builds the list directly so those writes stay type-safe.
const MODEL741_CHILDREN: [(&str, &[i32]); 32] = [
    ("n", &[3, 8, 9]),
    ("n", &[2, 8, 10]),
    ("p", &[11, 12, 9]),
    ("p", &[11, 13, 10]),
    ("n", &[14, 12, 1]),
    ("n", &[14, 13, 5]),
    ("n", &[12, 7, 14]),
    ("p", &[8, 8, 7]),
    ("p", &[8, 11, 7]),
    ("n", &[17, 11, 16]),
    ("n", &[17, 17, 4]),
    ("p", &[18, 18, 7]),
    ("p", &[18, 20, 7]),
    ("n", &[20, 7, 25]),
    ("n", &[13, 22, 24]),
    ("n", &[21, 20, 22]),
    ("n", &[25, 20, 6]),
    ("n", &[24, 22, 23]),
    ("p", &[22, 4, 15]),
    ("n", &[23, 13, 4]),
    ("c", &[13, 20]),
    ("r", &[15, 6]),
    ("r", &[6, 25]),
    ("r", &[4, 1]),
    ("r", &[4, 14]),
    ("r", &[4, 5]),
    ("r", &[4, 16]),
    ("r", &[4, 24]),
    ("r", &[4, 23]),
    ("r", &[17, 18]),
    ("r", &[22, 21]),
    ("r", &[21, 20]),
];
const MODEL741_NODES: [i32; 5] = [2, 3, 6, 7, 4];

/// The LM324 model, with the parameters the original stores in
/// `lm324ModelDump`: `(kind, nodes, flag, beta or value, second value)`.
const MODEL324_CHILDREN: [(&str, &[i32], bool, f64, f64); 18] = [
    ("n", &[1, 2, 3], true, 10000.0, 0.0),
    ("i", &[4, 3], false, 0.000006, 0.0),
    ("n", &[2, 2, 5], false, 100.0, 0.0),
    ("n", &[2, 6, 5], false, 100.0, 0.0),
    ("c", &[6, 7], false, 1e-11, 0.0),
    ("i", &[4, 8], false, 0.000004, 0.0),
    ("i", &[4, 7], false, 0.0001, 0.0),
    ("n", &[8, 4, 9], false, 100.0, 0.0),
    ("n", &[7, 4, 10], false, 100.0, 0.0),
    ("n", &[10, 4, 11], false, 100.0, 0.0),
    ("n", &[11, 7, 12], false, 100.0, 0.0),
    ("r", &[11, 12], false, 25.0, 0.0),
    ("n", &[7, 5, 12], true, 100.0, 0.0),
    ("i", &[12, 5], false, 0.00005, 0.0),
    ("n", &[6, 5, 8], true, 100.0, 0.0),
    ("r", &[9, 5], false, 10000.0, 0.0),
    ("n", &[9, 7, 5], false, 100.0, 0.0),
    ("n", &[13, 6, 3], true, 10000.0, 0.0),
];
const MODEL324_NODES: [i32; 5] = [1, 13, 12, 4, 5];

/// `OpAmpRealElm` — a transistor-level 741 or LM324.
pub struct OpAmpRealElm {
    pub comp: CompositeElm,
    pub model_type: i32,
    pub opheight: i32,
    pub opwidth: i32,
    pub cur_counts: [f64; 5],
    pub slew_rate: f64,
    pub current_limit: f64,
    pub cap_value: f64,
    pub grid_size: i32,
    pub in1p: [Point; 2],
    pub in2p: [Point; 2],
    pub textp: [Point; 2],
    pub rail1p: [Point; 2],
    pub rail2p: [Point; 2],
    pub triangle: Polygon,
}

impl CompositeExtras for OpAmpRealElm {
    fn post_reset(&mut self) {
        self.cur_counts = [0.0; 5];
    }
}

/// `TransistorElm` child with an explicit beta.
fn transistor_child(pnp: bool, beta: f64, models: &mut ModelStore) -> Box<dyn Elm> {
    let mut t = TransistorElm::new(0, 0, pnp, models);
    t.beta = beta;
    Box::new(t)
}

fn resistor_child(r: f64) -> Box<dyn Elm> {
    let mut e = ResistorElm::new(0, 0);
    e.resistance = r;
    Box::new(e)
}

fn capacitor_child(c: f64, voltdiff: f64) -> Box<dyn Elm> {
    let mut e = CapacitorElm::new(0, 0);
    e.capacitance = c;
    e.voltdiff = voltdiff;
    Box::new(e)
}

fn current_child(i: f64) -> Box<dyn Elm> {
    let mut e = CurrentElm::new(0, 0);
    e.current_value = i;
    Box::new(e)
}

impl OpAmpRealElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore, grid_size: i32) -> Self {
        let mut e = OpAmpRealElm {
            comp: CompositeElm::new(x, y),
            model_type: MODEL_741,
            opheight: 16,
            opwidth: 32,
            cur_counts: [0.0; 5],
            slew_rate: 0.6,
            current_limit: DEFAULT_CURRENT_LIMIT,
            cap_value: 0.0,
            grid_size,
            in1p: [Point::new(0, 0); 2],
            in2p: [Point::new(0, 0); 2],
            textp: [Point::new(0, 0); 2],
            rail1p: [Point::new(0, 0); 2],
            rail2p: [Point::new(0, 0); 2],
            triangle: Polygon::new(),
        };
        e.comp.base.no_diagonal = true;
        e.init_model(models);
        e
    }

    #[allow(clippy::too_many_arguments)] // one argument per original parameter
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
        grid_size: i32,
    ) -> Self {
        let mut e = OpAmpRealElm {
            comp: CompositeElm::from_dump(x1, y1, x2, y2, f),
            model_type: MODEL_741,
            opheight: 16,
            opwidth: 32,
            cur_counts: [0.0; 5],
            slew_rate: 0.6,
            current_limit: DEFAULT_CURRENT_LIMIT,
            cap_value: 0.0,
            grid_size,
            in1p: [Point::new(0, 0); 2],
            in2p: [Point::new(0, 0); 2],
            textp: [Point::new(0, 0); 2],
            rail1p: [Point::new(0, 0); 2],
            rail2p: [Point::new(0, 0); 2],
            triangle: Polygon::new(),
        };
        e.comp.base.no_diagonal = true;
        e.slew_rate = toks.next_f64().unwrap_or(0.6);
        e.cap_value = toks.next_f64().unwrap_or(0.0);
        e.current_limit = DEFAULT_CURRENT_LIMIT;
        e.model_type = MODEL_741;
        if let Some(v) = toks.next_f64() {
            e.current_limit = v;
        }
        if let Some(v) = toks.next_i32() {
            e.model_type = v;
        }
        e.init_model(models);
        e
    }

    /// `initModel()` — the children are never dumped (`dumpWithMask(0)`), so
    /// they are always rebuilt here.
    fn init_model(&mut self, models: &mut ModelStore) {
        self.comp.base.flags |= COMP_FLAG_ESCAPE;
        if self.model_type == MODEL_741 {
            self.init741(models);
        } else if self.model_type == MODEL_324 {
            self.init324(models);
        }
        self.cur_counts = [0.0; 5];
        self.set_points();
        self.comp
            .base
            .alloc(self.comp.post_count() + self.comp.internal_node_count());
    }

    fn init741(&mut self, models: &mut ModelStore) {
        let current_mult = self.current_limit / DEFAULT_CURRENT_LIMIT;
        let mut children: Vec<(Box<dyn Elm>, Vec<i32>)> = Vec::new();
        for (i, (kind, nodes)) in MODEL741_CHILDREN.iter().enumerate() {
            // Q14 (index 13) and Q20 (index 18) get the scaled beta.
            let beta = if i == 13 || i == 18 {
                current_mult * 100.0
            } else {
                100.0
            };
            let child: Box<dyn Elm> = match *kind {
                "n" => transistor_child(false, beta, models),
                "p" => transistor_child(true, beta, models),
                "c" => capacitor_child(30e-12 / (self.slew_rate / 0.6), self.cap_value),
                "r" => {
                    let idx = i - 21;
                    let mut r = MODEL741_RESISTANCES[idx];
                    if i == 21 || i == 22 {
                        r /= current_mult;
                    }
                    resistor_child(r)
                }
                _ => resistor_child(1000.0),
            };
            children.push((child, nodes.to_vec()));
        }
        self.comp.assemble(children, &MODEL741_NODES);
    }

    fn init324(&mut self, models: &mut ModelStore) {
        let current_mult = self.current_limit / DEFAULT_CURRENT_LIMIT;
        let mut children: Vec<(Box<dyn Elm>, Vec<i32>)> = Vec::new();
        for (i, (kind, nodes, pnp, first, _second)) in MODEL324_CHILDREN.iter().enumerate() {
            let child: Box<dyn Elm> = match *kind {
                "n" => {
                    let beta = if i == 9 || i == 10 || i == 12 || i == 16 {
                        current_mult * 100.0
                    } else {
                        *first
                    };
                    transistor_child(*pnp, beta, models)
                }
                "i" => current_child(*first),
                "c" => capacitor_child(10e-12 / (self.slew_rate / 0.55), self.cap_value),
                _ => {
                    let mut r = *first;
                    if i == 11 {
                        r /= current_mult;
                    }
                    resistor_child(r)
                }
            };
            children.push((child, nodes.to_vec()));
        }
        self.comp.assemble(children, &MODEL324_NODES);
    }

    /// `getCapacitor()`'s stored voltage, read back from its own dump.
    fn capacitor_voltdiff(&self) -> f64 {
        let idx = if self.model_type == MODEL_741 { 20 } else { 4 };
        match self.comp.comp_elm_list.get(idx) {
            // 'c' x y x2 y2 flags capacitance voltdiff initialVoltage
            Some(c) => child_dump_field(c.as_ref(), 7),
            None => self.cap_value,
        }
    }

    fn swapped(&self) -> bool {
        self.comp.base.flags & OPAMP_REAL_FLAG_SWAP != 0
    }
}

impl_composite!(OpAmpRealElm, ElmKind::OpAmpReal, 409, '\0', {
    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        true
    }
    fn dump(&self) -> String {
        format!(
            "{}{} {} {} {} {}",
            self.dump_base(),
            self.comp.dump_elements_masked(0),
            self.slew_rate,
            self.capacitor_voltdiff(),
            self.current_limit,
            self.model_type
        )
    }
    fn get_voltage_diff(&self) -> f64 {
        self.comp.base.volts[1] - self.comp.base.volts[0]
    }
    fn set_points(&mut self) {
        self.base_set_points();
        let mut ww = self.opwidth;
        if (ww as f64) > self.comp.base.dn / 2.0 {
            ww = (self.comp.base.dn / 2.0) as i32;
        }
        self.calc_leads(ww * 2);
        let hs = self.opheight * self.comp.base.dsign;
        let hsswap = if self.swapped() { -hs } else { hs };
        let (lead1, lead2, point1, point2) = (
            self.comp.base.lead1,
            self.comp.base.lead2,
            self.comp.base.point1,
            self.comp.base.point2,
        );
        let (a0, b0) = interp_point2(point1, point2, 0.0, hsswap as f64);
        self.in1p[0] = a0;
        self.in2p[0] = b0;
        let (a1, b1) = interp_point2(lead1, lead2, 0.0, hsswap as f64);
        self.in1p[1] = a1;
        self.in2p[1] = b1;
        let (t0, t1) = interp_point2(lead1, lead2, 0.2, hsswap as f64);
        self.textp[0] = t0;
        self.textp[1] = t1;
        // The rails sit as close to the middle as the grid allows.
        let dn = self.comp.base.dn;
        let rail_pos = 0.5 - ((dn / 2.0) % self.grid_size as f64) / (ww as f64 * 2.0);
        let (r1a, r2a) = interp_point2(lead1, lead2, rail_pos, (hs * 2) as f64 * (1.0 - rail_pos));
        self.rail1p[1] = r1a;
        self.rail2p[1] = r2a;
        let (r1b, r2b) = interp_point2(lead1, lead2, rail_pos, (hs * 2) as f64);
        self.rail1p[0] = r1b;
        self.rail2p[0] = r2b;
        let (p0, p1) = interp_point2(lead1, lead2, 0.0, (hs * 2) as f64);
        self.triangle = Polygon::new();
        for p in [p0, p1, lead2] {
            self.triangle.add_point(p.x, p.y);
        }
        self.comp.set_post(0, self.in1p[0]);
        self.comp.set_post(1, self.in2p[0]);
        self.comp.set_post(2, point2);
        self.comp.set_post(3, self.rail1p[0]);
        self.comp.set_post(4, self.rail2p[0]);
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let opheight = self.opheight;
        let (point1, point2, lead2) = (
            self.comp.base.point1,
            self.comp.base.point2,
            self.comp.base.lead2,
        );
        self.set_bbox_pts(point1, point2, (opheight * 2) as f64);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.comp.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, self.in1p[0], self.in1p[1]);
        let c = ctx.voltage_color(self.comp.base.volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, self.in2p[0], self.in2p[1]);
        let c = ctx.voltage_color(self.comp.base.volts[2], hl);
        d.set_color(&c);
        draw_thick_line(d, lead2, point2);
        let c = ctx.voltage_color(self.comp.base.volts[3], hl);
        d.set_color(&c);
        draw_thick_line(d, self.rail1p[0], self.rail1p[1]);
        let c = ctx.voltage_color(self.comp.base.volts[4], hl);
        d.set_color(&c);
        draw_thick_line(d, self.rail2p[0], self.rail2p[1]);
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        if let Some(pc) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&pc);
        }
        draw_thick_polygon(d, &self.triangle.xpoints, &self.triangle.ypoints);
        let (size, bold) = ctx.s.units_font;
        d.set_font(size, bold);
        draw_centered_text(d, "-", self.textp[0].x, self.textp[0].y - 2);
        draw_centered_text(d, "+", self.textp[1].x, self.textp[1].y);
        for i in 0..5 {
            self.cur_counts[i] =
                crate::elm::dot_count_add(self.get_current_into_node(i), self.cur_counts[i], ctx.s);
        }
        self.draw_dots_range(d, ctx, self.in1p[1], self.in1p[0], self.cur_counts[0]);
        self.draw_dots_range(d, ctx, self.in2p[1], self.in2p[0], self.cur_counts[1]);
        self.draw_dots_range(d, ctx, lead2, point2, self.cur_counts[2]);
        // The rail leads are not always a multiple of the dot pitch apart, so
        // the original runs these two backwards to keep the dots aligned.
        self.draw_dots_range(d, ctx, self.rail1p[0], self.rail1p[1], -self.cur_counts[3]);
        self.draw_dots_range(d, ctx, self.rail2p[0], self.rail2p[1], -self.cur_counts[4]);
        self.draw_posts(d, ctx);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        let ty = if self.model_type == MODEL_741 {
            "LM741"
        } else {
            "LM324"
        };
        arr[0] = format!("op-amp ({ty})");
        arr[1] = format!("V+ = {}", units::get_voltage_text(self.comp.base.volts[1]));
        arr[2] = format!("V- = {}", units::get_voltage_text(self.comp.base.volts[0]));
        arr[3] = format!(
            "Vout = {}",
            units::get_voltage_text(self.comp.base.volts[2])
        );
        arr[4] = format!(
            "Iout = {}",
            units::get_current_text(self.get_current_into_node(2))
        );
    }
    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::text("Slew Rate (V/usec)", self.slew_rate)),
            1 => Some(EditInfo::text(
                "Output Current Limit (A)",
                self.current_limit,
            )),
            2 => Some(EditInfo::checkbox(
                "Swap Inputs",
                0.0,
                self.comp.base.flags & OPAMP_REAL_FLAG_SWAP != 0,
            )),
            3 => Some(EditInfo::choice(
                "Model",
                vec!["LM741".to_string(), "LM324".to_string()],
                self.model_type,
            )),
            _ => None,
        }
    }
    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, st: &mut State) {
        match n {
            0 => {
                self.slew_rate = ei.value;
                let _ = st;
                self.init_model_with_no_models();
            }
            1 => {
                self.current_limit = ei.value;
                self.init_model_with_no_models();
            }
            2 => {
                if ei.checked() {
                    self.comp.base.flags |= OPAMP_REAL_FLAG_SWAP;
                } else {
                    self.comp.base.flags &= !OPAMP_REAL_FLAG_SWAP;
                }
                self.set_points();
            }
            3 => {
                self.model_type = ei.selected();
                self.cap_value = 0.0;
                self.init_model_with_no_models();
            }
            _ => {}
        }
    }
});

impl OpAmpRealElm {
    /// `setEditValue` re-runs `initModel`, which needs the model store that the
    /// edit path does not carry. The children here are all built from the
    /// built-in table with no file-defined models, so a fresh store is
    /// equivalent; `refresh_model` re-inits against the real one when it is
    /// available.
    fn init_model_with_no_models(&mut self) {
        let mut models = ModelStore::new();
        self.init_model(&mut models);
    }
}

// --- OptocouplerElm -------------------------------------------------------

/// `OptocouplerElm`'s transfer curve, from
/// <http://www.cel.com/pdf/appnotes/an3017.pdf>.
const OPTOCOUPLER_EXPR: &str = "max(0,min(.0001, select(i-.003, (-80000000000*(i)^5+800000000*(i)^4-3000000*(i)^3+5177.2*(i)^2+.2453*(i)-.00005)*1.04/700, (9000000*(i)^5-998113*(i)^4+42174*(i)^3-861.32*(i)^2+9.0836*(i)-.0078)*.945/700)))";
const OPTOCOUPLER_MODEL: &str = "DiodeElm 6 1\rCCCSElm 1 2 3 4\rNTransistorElm 3 4 5";
const OPTOCOUPLER_NODES: [i32; 4] = [6, 2, 4, 5];

pub struct OptocouplerElm {
    pub comp: CompositeElm,
    pub csize: i32,
    pub cspc: i32,
    pub cspc2: i32,
    pub rect_x: [i32; 4],
    pub rect_y: [i32; 4],
    pub stubs: [Point; 4],
    pub cur_counts: [f64; 4],
    pub diode_index: usize,
    pub transistor_index: usize,
}

impl CompositeExtras for OptocouplerElm {
    fn post_reset(&mut self) {
        self.cur_counts = [0.0; 4];
    }
}

impl OptocouplerElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore) -> Self {
        let mut e = OptocouplerElm {
            comp: CompositeElm::new(x, y),
            csize: 2,
            cspc: 16,
            cspc2: 32,
            rect_x: [0; 4],
            rect_y: [0; 4],
            stubs: [Point::new(0, 0); 4],
            cur_counts: [0.0; 4],
            diode_index: 0,
            transistor_index: 2,
        };
        // The optocoupler never dumps its children: `dump()` uses mask 0, so
        // they are rebuilt from the model every time.
        e.comp
            .load_composite(None, OPTOCOUPLER_MODEL, &OPTOCOUPLER_NODES, models, 16);
        e.finish_setup();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, models: &mut ModelStore) -> Self {
        let mut e = OptocouplerElm {
            comp: CompositeElm::from_dump(x1, y1, x2, y2, f),
            csize: 2,
            cspc: 16,
            cspc2: 32,
            rect_x: [0; 4],
            rect_y: [0; 4],
            stubs: [Point::new(0, 0); 4],
            cur_counts: [0.0; 4],
            diode_index: 0,
            transistor_index: 2,
        };
        // Pass no token stream: the children are not in the file.
        e.comp
            .load_composite(None, OPTOCOUPLER_MODEL, &OPTOCOUPLER_NODES, models, 16);
        e.finish_setup();
        e
    }

    /// `initOptocoupler()`.
    fn finish_setup(&mut self) {
        self.comp.base.no_diagonal = true;
        // The CCCS child's transfer curve and the transistor's beta are set
        // through the edit contract: `dyn Elm` cannot be downcast, and both
        // parameters have an edit row.
        if let Some(cccs) = self.comp.comp_elm_list.get_mut(1) {
            set_child_text_param(cccs.as_mut(), 0, OPTOCOUPLER_EXPR);
        }
        if let Some(tr) = self.comp.comp_elm_list.get_mut(2) {
            set_child_param(tr.as_mut(), 0, 700.0);
        }
        self.cur_counts = [0.0; 4];
        self.comp
            .base
            .alloc(self.comp.post_count() + self.comp.internal_node_count());
        self.set_points();
    }

    /// `setPin(n, px, py, dx, dy, dax, day, sx, sy)`.
    #[allow(clippy::too_many_arguments)]
    fn set_pin(
        &mut self,
        n: usize,
        px: i32,
        py: i32,
        dx: i32,
        dy: i32,
        dax: i32,
        day: i32,
        sx: i32,
        sy: i32,
    ) {
        let pos = (n % 2) as i32;
        let xa = px + self.cspc2 * dx * pos + sx;
        let ya = py + self.cspc2 * dy * pos + sy;
        self.comp
            .set_post(n, Point::new(xa + dax * self.cspc2, ya + day * self.cspc2));
        self.stubs[n] = Point::new(xa + dax * self.cspc, ya + day * self.cspc);
    }
}

impl_composite!(OptocouplerElm, ElmKind::Optocoupler, 407, '\0', {
    fn connection(&self, n1: usize, n2: usize) -> bool {
        n1 / 2 == n2 / 2
    }
    /// A chip-sized package laid out from `(x, y)`.
    fn resizable(&self) -> bool {
        false
    }
    fn dump(&self) -> String {
        format!("{}{}", self.dump_base(), self.comp.dump_elements_masked(0))
    }
    fn set_points(&mut self) {
        self.base_set_points();
        let cspc = self.cspc;
        let cspc2 = self.cspc2;
        let x0 = self.comp.base.x + cspc2;
        let y0 = self.comp.base.y;
        let xr = x0 - cspc;
        let yr = y0 - cspc / 2;
        let size_x = 2;
        let size_y = 2;
        let xs = size_x * cspc2;
        let ys = size_y * cspc2 - cspc;
        self.rect_x = [xr, xr + xs, xr + xs, xr];
        self.rect_y = [yr, yr, yr + ys, yr + ys];
        self.set_bbox(xr, yr, self.rect_x[2], self.rect_y[2]);
        self.csize = 2;
        self.cspc = 8 * self.csize;
        self.cspc2 = self.cspc * 2;
        self.set_pin(0, x0, y0, 0, 1, -1, 0, 0, 0);
        self.set_pin(1, x0, y0, 0, 1, -1, 0, 0, 0);
        self.set_pin(2, x0, y0, 0, 1, 1, 0, xs - cspc2, 0);
        self.set_pin(3, x0, y0, 0, 1, 1, 0, xs - cspc2, 0);
        let p0 = self.comp.post(0);
        let p1 = self.comp.post(1);
        if let Some(diode) = self.comp.comp_elm_list.get_mut(self.diode_index) {
            diode.set_position(p0.x + 32, p0.y, p1.x + 32, p1.y);
            self.stubs[0] = diode.post(0);
            self.stubs[1] = diode.post(1);
        }
        let p2 = self.comp.post(2);
        let p3 = self.comp.post(3);
        let midp = (p2.y + p3.y) / 2;
        if let Some(tr) = self.comp.comp_elm_list.get_mut(self.transistor_index) {
            tr.set_position(p2.x - 40, midp, p2.x - 24, midp);
            self.stubs[2] = tr.post(1);
            self.stubs[3] = tr.post(2);
        }
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = self.needs_highlight(ctx);
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        draw_thick_polygon(d, &self.rect_x, &self.rect_y);
        for i in 0..4 {
            let c = ctx.voltage_color(self.comp.base.volts[i], hl);
            d.set_color(&c);
            let a = self.comp.post(i);
            let b = self.stubs[i];
            draw_thick_line(d, a, b);
            self.cur_counts[i] = crate::elm::dot_count_add(
                -self.get_current_into_node(i),
                self.cur_counts[i],
                ctx.s,
            );
            self.draw_dots_range(d, ctx, a, b, self.cur_counts[i]);
        }
        // The diode and the transistor are drawn inside the package.
        if let Some(child) = self.comp.comp_elm_list.get_mut(self.diode_index) {
            child.draw(d, ctx);
        }
        if let Some(child) = self.comp.comp_elm_list.get_mut(self.transistor_index) {
            child.draw(d, ctx);
        }
        self.draw_posts(d, ctx);
        // The little arrows showing the optical link.
        d.set_color(&ctx.s.light_gray_color.clone());
        let sx = self.stubs[0].x + 2;
        let sy = (self.stubs[0].y + self.stubs[1].y) / 2;
        for i in 0..2 {
            let y = sy + i * 10 - 5;
            let p1 = Point::new(sx, y);
            let p2 = Point::new(sx + 20, y);
            let poly = self.calc_arrow(p1, p2, 5.0, 2.0);
            d.fill_polygon(&poly.xpoints, &poly.ypoints);
            d.draw_line(sx + 10, y, sx + 15, y);
        }
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "optocoupler".to_string();
        arr[1] = format!(
            "Iin = {}",
            units::get_current_text(self.get_current_into_node(0))
        );
        arr[2] = format!(
            "Iout = {}",
            units::get_current_text(self.get_current_into_node(2))
        );
    }
});

// --- DarlingtonElm --------------------------------------------------------

const DARLINGTON_MODEL_NPN: &str = "NTransistorElm 1 2 4\rNTransistorElm 4 2 3";
const DARLINGTON_MODEL_PNP: &str = "PTransistorElm 1 2 4\rPTransistorElm 4 2 3";
const DARLINGTON_NODES: [i32; 3] = [1, 2, 3];

/// `DarlingtonElm` — two transistors in one package.
pub struct DarlingtonElm {
    pub comp: CompositeElm,
    pub pnp: i32,
    pub curcount_c: f64,
    pub curcount_e: f64,
    pub curcount_b: f64,
    pub rect: [Point; 4],
    pub coll: [Point; 2],
    pub coll2: [Point; 2],
    pub emit: [Point; 2],
    pub base_pt: Point,
    pub rect_poly: Polygon,
    pub arrow_poly: Polygon,
}

impl CompositeExtras for DarlingtonElm {
    fn post_reset(&mut self) {
        self.curcount_c = 0.0;
        self.curcount_e = 0.0;
        self.curcount_b = 0.0;
    }
}

impl DarlingtonElm {
    pub fn new(x: i32, y: i32, pnpflag: bool, models: &mut ModelStore, grid_size: i32) -> Self {
        let mut e = DarlingtonElm::blank(x, y, 0);
        e.pnp = if pnpflag { -1 } else { 1 };
        e.comp.base = Base::at(x, y);
        e.comp.base.no_diagonal = true;
        // The original picks the NPN children and then flips their `pnp` field.
        // Choosing the matching model string up front is the same thing, and it
        // is what a reloaded element sees anyway (the child dumps carry `pnp`).
        let model = if pnpflag {
            DARLINGTON_MODEL_PNP
        } else {
            DARLINGTON_MODEL_NPN
        };
        e.comp
            .load_composite(None, model, &DARLINGTON_NODES, models, grid_size);
        e.after_load();
        e
    }

    #[allow(clippy::too_many_arguments)] // one argument per original parameter
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
        grid_size: i32,
    ) -> Self {
        let mut e = DarlingtonElm::blank(x1, y1, f);
        e.comp = CompositeElm::from_dump(x1, y1, x2, y2, f);
        e.comp.base.no_diagonal = true;
        e.comp.load_composite(
            Some(toks),
            DARLINGTON_MODEL_NPN,
            &DARLINGTON_NODES,
            models,
            grid_size,
        );
        e.pnp = toks.next_i32().unwrap_or(1);
        e.after_load();
        e
    }

    fn blank(x: i32, y: i32, f: i32) -> Self {
        DarlingtonElm {
            comp: CompositeElm::from_dump(x, y, x, y, f),
            pnp: 1,
            curcount_c: 0.0,
            curcount_e: 0.0,
            curcount_b: 0.0,
            rect: [Point::new(0, 0); 4],
            coll: [Point::new(0, 0); 2],
            coll2: [Point::new(0, 0); 2],
            emit: [Point::new(0, 0); 2],
            base_pt: Point::new(0, 0),
            rect_poly: Polygon::new(),
            arrow_poly: Polygon::new(),
        }
    }

    fn after_load(&mut self) {
        self.curcount_c = 0.0;
        self.curcount_e = 0.0;
        self.curcount_b = 0.0;
        self.comp
            .base
            .alloc(self.comp.post_count() + self.comp.internal_node_count());
        self.set_points();
    }
}

impl_composite!(DarlingtonElm, ElmKind::DarlingtonElm, 400, '\0', {
    fn connection(&self, n1: usize, n2: usize) -> bool {
        self.comp.get_connection(n1, n2)
    }
    fn dump(&self) -> String {
        format!(
            "{}{} {}",
            self.dump_base(),
            self.comp.dump_elements(),
            self.pnp
        )
    }
    fn set_points(&mut self) {
        self.base_set_points();
        let hs = 16;
        let dsign = self.comp.base.dsign;
        let hs2 = hs * dsign * self.pnp;
        let (point1, point2) = (self.comp.base.point1, self.comp.base.point2);
        let dn = self.comp.base.dn;
        let (c0, e0) = interp_point2(point1, point2, 1.0, hs2 as f64);
        self.coll[0] = c0;
        self.emit[0] = e0;
        self.coll2[0] =
            interp_point_offset(point1, point2, 1.0, (hs2 - 5 * dsign * self.pnp) as f64);
        let (r0, r1) = interp_point2(point1, point2, 1.0 - 16.0 / dn, hs as f64);
        self.rect[0] = r0;
        self.rect[1] = r1;
        let (r2, r3) = interp_point2(point1, point2, 1.0 - 13.0 / dn, hs as f64);
        self.rect[2] = r2;
        self.rect[3] = r3;
        let (c1, e1) = interp_point2(
            point1,
            point2,
            1.0 - 13.0 / dn,
            (6 * dsign * self.pnp) as f64,
        );
        self.coll[1] = c1;
        self.emit[1] = e1;
        self.coll2[1] =
            interp_point_offset(point1, point2, 1.0 - 13.0 / dn, (dsign * self.pnp) as f64);
        self.base_pt = interp_point(point1, point2, 1.0 - 16.0 / dn);
        self.rect_poly = Polygon::new();
        for p in [self.rect[0], self.rect[2], self.rect[3], self.rect[1]] {
            self.rect_poly.add_point(p.x, p.y);
        }
        self.arrow_poly = if self.pnp == 1 {
            self.calc_arrow(self.emit[1], self.emit[0], 8.0, 4.0)
        } else {
            let pt = interp_point_offset(
                point1,
                point2,
                1.0 - 11.0 / dn,
                (-5 * dsign * self.pnp) as f64,
            );
            self.calc_arrow(self.emit[0], pt, 8.0, 4.0)
        };
        self.comp.set_post(0, point1);
        self.comp.set_post(1, self.coll[0]);
        self.comp.set_post(2, self.emit[0]);
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2) = (self.comp.base.point1, self.comp.base.point2);
        self.set_bbox_pts(point1, point2, 16.0);
        let hl = self.needs_highlight(ctx);
        if let Some(pc) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&pc);
        }
        // collector
        let c = ctx.voltage_color(self.comp.base.volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, self.coll[0], self.coll[1]);
        draw_thick_line(d, self.coll2[0], self.coll2[1]);
        draw_thick_line(d, self.coll[0], self.coll2[0]);
        // emitter
        let c = ctx.voltage_color(self.comp.base.volts[2], hl);
        d.set_color(&c);
        draw_thick_line(d, self.emit[0], self.emit[1]);
        // arrow
        d.set_color(&ctx.s.light_gray_color.clone());
        d.fill_polygon(&self.arrow_poly.xpoints, &self.arrow_poly.ypoints);
        // base
        let c = ctx.voltage_color(self.comp.base.volts[0], hl);
        d.set_color(&c);
        if ctx.s.power_check {
            d.set_color(&crate::color::Color::GRAY);
        }
        draw_thick_line(d, point1, self.base_pt);
        self.curcount_b =
            crate::elm::dot_count_add(self.get_current_into_node(0), self.curcount_b, ctx.s);
        self.draw_dots_range(d, ctx, self.base_pt, point1, self.curcount_b);
        self.curcount_c =
            crate::elm::dot_count_add(self.get_current_into_node(1), self.curcount_c, ctx.s);
        self.draw_dots_range(d, ctx, self.coll[1], self.coll[0], self.curcount_c);
        self.curcount_e =
            crate::elm::dot_count_add(self.get_current_into_node(2), self.curcount_e, ctx.s);
        self.draw_dots_range(d, ctx, self.emit[1], self.emit[0], self.curcount_e);
        let c = ctx.voltage_color(self.comp.base.volts[0], hl);
        d.set_color(&c);
        if let Some(pc) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&pc);
        }
        d.fill_polygon(&self.rect_poly.xpoints, &self.rect_poly.ypoints);
        if (hl || ctx.is_dragging()) && self.comp.base.dy == 0 {
            d.set_color(&ctx.s.white_color.clone());
            let ds = if self.comp.base.dx >= 0 { 1 } else { -1 };
            d.draw_string("B", self.base_pt.x - 10 * ds, self.base_pt.y - 5);
            d.draw_string("C", self.coll[0].x - 3 + 9 * ds, self.coll[0].y + 4);
            d.draw_string("E", self.emit[0].x - 3 + 9 * ds, self.emit[0].y + 4);
        }
        self.draw_posts(d, ctx);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        let kind = if self.pnp == -1 { "PNP" } else { "NPN" };
        arr[0] = format!("darlington pair ({kind})");
        let v = self.comp.base.volts.clone();
        arr[1] = format!(
            "Ic = {}",
            units::get_current_text(-self.get_current_into_node(1))
        );
        arr[2] = format!(
            "Ib = {}",
            units::get_current_text(-self.get_current_into_node(0))
        );
        arr[3] = format!("Vbe = {}", units::get_voltage_text(v[0] - v[2]));
        arr[4] = format!("Vbc = {}", units::get_voltage_text(v[0] - v[1]));
        arr[5] = format!("Vce = {}", units::get_voltage_text(v[1] - v[2]));
    }
});

// --- CustomCompositeElm ---------------------------------------------------

/// `CustomCompositeElm` — an instance of a user-defined subcircuit.
pub struct CustomCompositeElm {
    pub comp: CompositeElm,
    pub model_name: String,
    pub post_count: usize,
    pub chip: ChipBase,
    /// The chip's own flag word; it is a separate object from the composite in
    /// the original too, so `FLAG_SMALL` here does not collide with the
    /// composite's `FLAG_ESCAPE`.
    pub chip_flags: i32,
    pub model: Option<CustomCompositeModel>,
    pub model_choices: Vec<String>,
}

impl CompositeExtras for CustomCompositeElm {}

impl CustomCompositeElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore, grid_size: i32) -> Self {
        let mut e = CustomCompositeElm {
            comp: CompositeElm::new(x, y),
            // The original reuses the last model the user picked; without a
            // GUI session that is always the default.
            model_name: "default".to_string(),
            post_count: 0,
            chip: ChipBase::new(),
            chip_flags: 0,
            model: None,
            model_choices: Vec::new(),
        };
        e.comp.base.flags |= COMP_FLAG_ESCAPE;
        e.update_models(None, models, grid_size);
        e
    }

    #[allow(clippy::too_many_arguments)] // one argument per original parameter
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
        grid_size: i32,
    ) -> Self {
        let mut e = CustomCompositeElm {
            comp: CompositeElm::from_dump(x1, y1, x2, y2, f),
            model_name: toks
                .next()
                .map(|t| unescape(&t))
                .unwrap_or_else(|| "default".to_string()),
            post_count: 0,
            chip: ChipBase::new(),
            chip_flags: 0,
            model: None,
            model_choices: Vec::new(),
        };
        e.update_models(Some(toks), models, grid_size);
        e
    }

    /// `CustomCompositeElm.updateModels`.
    ///
    /// `st` supplies the children's parameters from the element's own save
    /// line; without it they are read from the model's `elmDump` text.
    pub fn update_models(
        &mut self,
        st: Option<&mut Tokens>,
        models: &mut ModelStore,
        grid_size: i32,
    ) {
        self.model_choices = models.custom_composite.keys().cloned().collect();
        let model = models.custom_composite_with_name(&self.model_name);
        self.model = Some(model.clone());
        if model.elm_dump.is_empty() && model.node_list.is_empty() {
            // Unknown model: the original returned with the element left empty.
            self.post_count = 0;
            return;
        }
        self.post_count = model.ext_list.len();
        let external: Vec<i32> = model.ext_list.iter().map(|e| e.node).collect();
        match st {
            Some(toks) => {
                self.comp.load_composite(
                    Some(toks),
                    &model.node_list,
                    &external,
                    models,
                    grid_size,
                );
            }
            None => {
                let mut t = Tokens::with_delims(&model.elm_dump, " ");
                self.comp.load_composite(
                    Some(&mut t),
                    &model.node_list,
                    &external,
                    models,
                    grid_size,
                );
            }
        }
        self.comp
            .base
            .alloc(self.comp.post_count() + self.comp.internal_node_count());
        self.set_points();
    }
}

impl_composite!(CustomCompositeElm, ElmKind::CustomComposite, 410, '\0', {
    fn connection(&self, n1: usize, n2: usize) -> bool {
        self.comp.get_connection(n1, n2)
    }
    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.dump_base(),
            escape(&self.model_name),
            self.comp.dump_elements()
        )
    }
    fn dump_model(&self) -> Option<String> {
        // The children's named models come first, as in the original; the
        // caller deduplicates by name.
        let mut s = String::new();
        for c in &self.comp.comp_elm_list {
            if let Some(m) = c.dump_model() {
                if !m.is_empty() {
                    if !s.is_empty() {
                        s.push('\n');
                    }
                    s.push_str(&m);
                }
            }
        }
        if let Some(model) = &self.model {
            if !model.elm_dump.is_empty() {
                if !s.is_empty() {
                    s.push('\n');
                }
                s.push_str(&model.dump());
            }
        }
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
    fn set_points(&mut self) {
        self.chip = ChipBase::new();
        self.chip.set_size(2, &mut self.chip_flags);
        if let Some(model) = &self.model {
            self.chip.size_x = model.size_x;
            self.chip.size_y = model.size_y;
        }
        let mut pins = Vec::new();
        if let Some(model) = &self.model {
            for e in &model.ext_list {
                let mut p = ChipPin::new(e.pos, e.side, &e.name);
                p.fix_name();
                pins.push(p);
            }
        }
        self.chip.pins = pins;
        let (x, y) = (self.comp.base.x, self.comp.base.y);
        let bbox = self.chip.set_points(x, y, self.chip_flags);
        self.comp.base.bbox = bbox;
        let n = self.post_count.min(self.chip.pins.len());
        for i in 0..n {
            let p = self.chip.post(i);
            self.comp.set_post(i, p);
        }
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let n = self.post_count.min(self.chip.pins.len());
        for i in 0..n {
            self.chip.pins[i].selected = self.needs_highlight(ctx);
            if i < self.comp.base.volts.len() {
                self.chip.pins[i].value = self.comp.base.volts[i] > 2.5;
            }
            self.chip.pins[i].current = self.get_current_into_node(i);
        }
        let volts = self.comp.base.volts.clone();
        let hl = self.needs_highlight(ctx);
        self.chip.draw_chip(d, ctx, &volts, hl);
        self.comp.base.bbox =
            self.chip
                .set_points(self.comp.base.x, self.comp.base.y, self.chip_flags);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        let name = self
            .model
            .as_ref()
            .map(|m| m.name.clone())
            .unwrap_or_default();
        arr[0] = format!("subcircuit ({name})");
        if let Some(model) = &self.model {
            for (i, e) in model.ext_list.iter().enumerate() {
                if i + 1 >= arr.len() {
                    break;
                }
                let v = self.comp.base.volts.get(i).copied().unwrap_or(0.0);
                arr[i + 1] = format!("{} = {}", e.name, units::get_voltage_text(v));
            }
        }
    }
    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => {
                // The Java dialog lists every model in the registry. The edit
                // contract has no access to `ModelStore`, so only the current
                // model is offered; `update_models` is the way to switch.
                let opts = if self.model_choices.is_empty() {
                    vec![self.model_name.clone()]
                } else {
                    self.model_choices.clone()
                };
                let sel = opts.iter().position(|m| *m == self.model_name).unwrap_or(0) as i32;
                Some(EditInfo::choice("Model Name", opts, sel))
            }
            1 => Some(EditInfo::button("Edit Model", "Edit Model")),
            _ => None,
        }
    }
    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 {
            // Switching models needs the registry to re-expand the netlist, so
            // the host must call `update_models` with its `ModelStore`.
            if let Some(name) = self.model_choices.get(ei.selected().max(0) as usize) {
                self.model_name = name.clone();
            }
        }
    }
});

// --- CrystalElm ------------------------------------------------------------

/// `CrystalElm.modelString`: the parallel (holder) capacitance straight across
/// the terminals, and the motional branch — series capacitance, inductance and
/// resistance — that gives quartz its very sharp series resonance.
const CRYSTAL_MODEL: &str = "CapacitorElm 1 2\rCapacitorElm 1 3\rInductorElm 3 4\rResistorElm 4 2";
/// `CrystalElm.modelExternalNodes`: the two posts are model nodes 1 and 2.
const CRYSTAL_NODES: [i32; 2] = [1, 2];

/// Child indices in [`CRYSTAL_MODEL`], in model order.
const CRYSTAL_PARALLEL_CAP: usize = 0;
const CRYSTAL_SERIES_CAP: usize = 1;
const CRYSTAL_INDUCTANCE: usize = 2;
const CRYSTAL_RESISTANCE: usize = 3;

/// `CrystalElm` — a quartz crystal, modelled as a four-part composite.
///
/// ## Addressing the children
///
/// `initCrystal()` in the original cast each child (`(CapacitorElm)
/// compElmList.get(0)`) and called its setter, and the undump constructor read
/// each parameter back the same way. `dyn Elm` cannot be downcast here, so this
/// port keeps the four values in typed fields of its own — the same four fields
/// the Java class has — and moves them to and from the children through the
/// edit contract (`edit_info`/`set_edit_value` row 0), which is exactly what the
/// generated edit dialog does and which every one of the four children defines
/// as its own value. The children stay in `comp.comp_elm_list`, so the save
/// format, the node table and the solver are unchanged.
///
/// The alternative — rebuilding the children from the parameter values — was
/// rejected because it would throw away the state the file records for them
/// (the motional capacitor's stored voltage and the inductor's current), which
/// the original's `initCrystal` deliberately preserves.
pub struct CrystalElm {
    pub comp: CompositeElm,
    /// `CapacitorElm` 0: the parallel (holder) capacitance.
    pub parallel_capacitance: f64,
    /// `CapacitorElm` 1: the motional series capacitance.
    pub series_capacitance: f64,
    /// `InductorElm` 2: the motional inductance.
    pub inductance: f64,
    /// `ResistorElm` 3: the motional resistance.
    pub resistance: f64,
    pub plate1: [Point; 2],
    pub plate2: [Point; 2],
    pub sandwich_points: [Point; 4],
}

impl CompositeExtras for CrystalElm {
    fn can_view_in_scope_override(&self) -> bool {
        // `CrystalElm.canViewInScope()` returns true, unlike every other
        // composite.
        true
    }
}

impl CrystalElm {
    pub fn new(x: i32, y: i32, models: &mut ModelStore, grid_size: i32) -> Self {
        let mut e = CrystalElm {
            comp: CompositeElm::new(x, y),
            parallel_capacitance: 28.7e-12,
            series_capacitance: 0.1e-12,
            inductance: 2.5e-3,
            resistance: 6.4,
            plate1: [Point::new(0, 0); 2],
            plate2: [Point::new(0, 0); 2],
            sandwich_points: [Point::new(0, 0); 4],
        };
        e.comp
            .load_composite(None, CRYSTAL_MODEL, &CRYSTAL_NODES, models, grid_size);
        e.comp
            .base
            .alloc(e.comp.post_count() + e.comp.internal_node_count());
        e.init_crystal();
        e
    }

    #[allow(clippy::too_many_arguments)] // one argument per original parameter
    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
        models: &mut ModelStore,
        grid_size: i32,
    ) -> Self {
        let mut e = CrystalElm {
            comp: CompositeElm::from_dump(x1, y1, x2, y2, f),
            parallel_capacitance: 28.7e-12,
            series_capacitance: 0.1e-12,
            inductance: 2.5e-3,
            resistance: 6.4,
            plate1: [Point::new(0, 0); 2],
            plate2: [Point::new(0, 0); 2],
            sandwich_points: [Point::new(0, 0); 4],
        };
        e.comp
            .load_composite(Some(toks), CRYSTAL_MODEL, &CRYSTAL_NODES, models, grid_size);
        e.comp
            .base
            .alloc(e.comp.post_count() + e.comp.internal_node_count());
        // The original read the four parameters back from the children it had
        // just loaded and then re-applied them; here the values come through the
        // same edit contract `init_crystal` writes them with.
        for child in [
            CRYSTAL_PARALLEL_CAP,
            CRYSTAL_SERIES_CAP,
            CRYSTAL_INDUCTANCE,
            CRYSTAL_RESISTANCE,
        ] {
            if let Some(v) = e.child_parameter(child) {
                match child {
                    CRYSTAL_PARALLEL_CAP => e.parallel_capacitance = v,
                    CRYSTAL_SERIES_CAP => e.series_capacitance = v,
                    CRYSTAL_INDUCTANCE => e.inductance = v,
                    _ => e.resistance = v,
                }
            }
        }
        e.init_crystal();
        e
    }

    /// Read child `i`'s value parameter (always edit row 0).
    fn child_parameter(&self, i: usize) -> Option<f64> {
        self.comp
            .comp_elm_list
            .get(i)
            .and_then(|c| child_param(c.as_ref(), 0))
    }

    /// `initCrystal()` — push the four parameter fields into the children.
    ///
    /// A child that already holds the right value is left alone: the inductor's
    /// edit setter re-runs `setup`, which would overwrite the current loaded
    /// from the file, whereas Java's `setInductance` only assigned the field.
    fn init_crystal(&mut self) {
        for (i, v) in [
            (CRYSTAL_PARALLEL_CAP, self.parallel_capacitance),
            (CRYSTAL_SERIES_CAP, self.series_capacitance),
            (CRYSTAL_INDUCTANCE, self.inductance),
            (CRYSTAL_RESISTANCE, self.resistance),
        ] {
            let Some(child) = self.comp.comp_elm_list.get_mut(i) else {
                continue;
            };
            if child_param(child.as_ref(), 0) == Some(v) {
                continue;
            }
            set_child_param(child.as_mut(), 0, v);
        }
    }
}

impl_composite!(CrystalElm, ElmKind::Crystal, 412, '\0', {
    /// `CompositeElm.getConnection` walks the children instead of assuming any
    /// two posts are joined, which is what the trait default would say.
    fn connection(&self, n1: usize, n2: usize) -> bool {
        self.comp.get_connection(n1, n2)
    }
    fn dump(&self) -> String {
        format!("{}{}", self.dump_base(), self.comp.dump_elements())
    }
    fn calculate_current(&mut self, _st: &mut State) {
        // `current = getCurrentIntoNode(1)`.
        self.comp.base.current = self.comp.current_into_node(1);
    }
    /// The same expression, computed on demand.
    ///
    /// The Java `calculateCurrent` above relies on `CircuitElm.setNodeVoltage`
    /// calling it, and `CompositeElm.setNodeVoltage` did; the port's
    /// [`CompositeElm::set_node_voltage`] deliberately does not (the base
    /// class's `calculateCurrent` is empty), so a composite's `current` would
    /// never be refreshed and the info panel, the scope's current reading and
    /// the moving dots would all sit at zero. Reading it back from the children
    /// is the same number and cannot go stale.
    fn get_current(&self) -> f64 {
        self.comp.current_into_node(1)
    }
    fn set_points(&mut self) {
        self.base_set_points();
        let (point1, point2) = (self.comp.base.point1, self.comp.base.point2);
        let dn = self.comp.base.dn;
        let f = (dn / 2.0 - 10.0) / dn;
        self.comp.base.lead1 = interp_point(point1, point2, f);
        self.comp.base.lead2 = interp_point(point1, point2, 1.0 - f);
        let (a, b) = interp_point2(point1, point2, f, 8.0);
        self.plate1 = [a, b];
        let (a, b) = interp_point2(point1, point2, 1.0 - f, 8.0);
        self.plate2 = [a, b];
        // The package outline; `interpPoint2` writes its two outputs in the
        // order (index 0, index 1) and (index 3, index 2), so the quad runs
        // around in order.
        let f2 = (dn / 2.0 - 5.0) / dn;
        let (s0, s1) = interp_point2(point1, point2, f2, 10.0);
        let (s3, s2) = interp_point2(point1, point2, 1.0 - f2, 10.0);
        self.sandwich_points = [s0, s1, s2, s3];
        // `CompositeElm.setPoints` does not place the posts for a subclass, so
        // the original did it here.
        self.comp.set_post(0, point1);
        self.comp.set_post(1, point2);
    }
    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hs = 12.0;
        let (point1, point2) = (self.comp.base.point1, self.comp.base.point2);
        let (lead1, lead2) = (self.comp.base.lead1, self.comp.base.lead2);
        self.set_bbox_pts(point1, point2, hs);
        let hl = self.needs_highlight(ctx);

        // first lead and plate
        let c = ctx.voltage_color(self.comp.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        if let Some(pc) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&pc);
        }
        draw_thick_line(d, self.plate1[0], self.plate1[1]);
        if ctx.s.power_check {
            d.set_color(&crate::color::Color::GRAY);
        }

        // second lead and plate
        let c = ctx.voltage_color(self.comp.base.volts[1], hl);
        d.set_color(&c);
        draw_thick_line(d, point2, lead2);
        if let Some(pc) = ctx.power_color(self.get_power(), hl) {
            d.set_color(&pc);
        }
        draw_thick_line(d, self.plate2[0], self.plate2[1]);

        // the package outline around both plates
        let v = 0.5 * (self.comp.base.volts[0] + self.comp.base.volts[1]);
        let c = ctx.voltage_color(v, hl);
        d.set_color(&c);
        for i in 0..4 {
            draw_thick_line(
                d,
                self.sandwich_points[i],
                self.sandwich_points[(i + 1) % 4],
            );
        }

        let cc = self.update_dot_count(ctx);
        if !ctx.is_dragging() {
            self.draw_dots_range(d, ctx, point1, lead1, cc);
            self.draw_dots_range(d, ctx, point2, lead2, -cc);
        }
        self.draw_posts(d, ctx);
    }
    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "crystal".to_string();
        // `getBasicInfo(arr)`.
        arr[1] = format!("I = {}", units::get_current_dtext(self.get_current()));
        arr[2] = format!("Vd = {}", units::get_voltage_dtext(self.get_voltage_diff()));
    }
    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            // The original linked this row to crystal.html; the port has no
            // link widget, so the unit is spelled out instead.
            0 => Some(EditInfo::text(
                "Parallel Capacitance (F)",
                self.parallel_capacitance,
            )),
            1 => Some(EditInfo::text(
                "Series Capacitance (F)",
                self.series_capacitance,
            )),
            2 => Some(EditInfo::text("Inductance (H)", self.inductance)),
            3 => Some(EditInfo::text("Resistance (ohms)", self.resistance)),
            _ => None,
        }
    }
    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        // Every row is rejected unless it is positive, as in the original.
        match n {
            0 if ei.value > 0.0 => self.parallel_capacitance = ei.value,
            1 if ei.value > 0.0 => self.series_capacitance = ei.value,
            2 if ei.value > 0.0 => self.inductance = ei.value,
            3 if ei.value > 0.0 => self.resistance = ei.value,
            _ => {}
        }
        self.init_crystal();
    }
});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::is_a;
    use crate::matrix::Matrix;
    use crate::parse::{dump_circuit, read_circuit};
    use crate::sim::{CircuitNode, RowInfo, Simulator, RC_NO_CENTER};

    const OPTS: &str = "$ 1 5e-6 10 50 5.0 50 50e-12";

    /// Load a one-element circuit.
    fn sim(body: &str) -> Simulator {
        let text = format!("{OPTS}\n{body}\n");
        let mut s = Simulator::new();
        read_circuit(&mut s, &text, RC_NO_CENTER);
        s
    }

    /// A `State` big enough for an element with `nodes` nodes and no matrix
    /// simplification, so a `do_step` can be observed directly.
    fn state_for(n: usize, node_count: usize) -> State {
        State {
            node_list: vec![CircuitNode::default(); node_count],
            matrix_size: n,
            matrix_full_size: n,
            matrix: Matrix::new(n),
            right_side: vec![0.0; n],
            orig_matrix: vec![0.0; n * n],
            orig_right_side: vec![0.0; n],
            row_info: vec![RowInfo::default(); n],
            permute: vec![0; n],
            time_step: 5e-6,
            ..State::default()
        }
    }

    fn read_dump(text: &str) -> String {
        let mut s = Simulator::new();
        read_circuit(&mut s, text, RC_NO_CENTER);
        dump_circuit(&s)
    }

    /// `read -> dump -> read -> dump` must be a fixed point.
    #[track_caller]
    fn assert_dump_round_trips(line: &str) {
        let d1 = read_dump(&format!("{OPTS}\n{line}\n"));
        let d2 = read_dump(&d1);
        assert_eq!(d1, d2, "dump is not idempotent for {line}");
    }

    fn first(s: &Simulator) -> &dyn Elm {
        s.elms.first().expect("no element").as_ref()
    }

    #[test]
    fn owned_types_all_map_to_a_kind() {
        for &t in OWNED_TYPES {
            assert!(is_ported(t), "is_ported({t})");
            assert!(kind_for_type(t).is_some(), "kind_for_type({t})");
            assert!(kind_for_type(t + 1).is_none() || is_ported(t + 1));
        }
        assert!(!is_ported(999));
        // Every owned class name builds something.
        let mut models = ModelStore::new();
        for name in OWNED_CLASSES {
            assert!(
                construct_element(name, 0, 0, &mut models).is_some(),
                "construct_element({name})"
            );
        }
    }

    #[test]
    fn hierarchy_matches_the_java_classes() {
        // CompositeElm subclasses.
        for k in [
            ElmKind::Comparator,
            ElmKind::Ota,
            ElmKind::OpAmpReal,
            ElmKind::Optocoupler,
            ElmKind::DarlingtonElm,
            ElmKind::CustomComposite,
            ElmKind::Crystal,
        ] {
            assert!(is_a(k, ElmKind::CompositeElm), "{k:?} is not a composite");
        }
        // OpAmpSwapElm extends OpAmpElm; both end at CircuitElm.
        assert!(is_a(ElmKind::OpAmpSwap, ElmKind::OpAmpElm));
        // SchmittElm extends InvertingSchmittElm, which extends CircuitElm
        // directly (it is *not* a GateElm).
        assert!(is_a(ElmKind::Schmitt, ElmKind::InvertingSchmittElm));
        assert!(is_a(ElmKind::Schmitt, ElmKind::CircuitElm));
        assert!(!is_a(ElmKind::Schmitt, ElmKind::Gate));
        // The controlled sources hang off ChipElm via VCCSElm.
        for k in [ElmKind::Vcvs, ElmKind::Ccvs, ElmKind::Cccs] {
            assert!(is_a(k, ElmKind::VCCSElm), "{k:?}");
        }
        assert!(is_a(ElmKind::Vccs, ElmKind::ChipElm));
        assert!(is_a(ElmKind::Cc2, ElmKind::CC2Elm));
        assert!(is_a(ElmKind::Cc2, ElmKind::ChipElm));
        // A tri-state buffer and an analog switch are plain CircuitElms.
        assert!(!is_a(ElmKind::TriState, ElmKind::Gate));
        assert!(is_a(ElmKind::AnalogSwitchElm, ElmKind::CircuitElm));
    }

    #[test]
    fn kinds_follow_the_dump_type() {
        for (line, kind) in [
            ("a 96 64 176 64 0", ElmKind::OpAmp),
            ("159 0 32 64 32 0", ElmKind::AnalogSwitchElm),
            ("160 96 32 160 32 0", ElmKind::AnalogSwitchElm),
            ("179 32 32 96 32 0 1.0", ElmKind::Cc2),
            ("180 32 32 96 32 0 0.1 1e10", ElmKind::TriState),
            ("182 96 48 160 48 0 0.5 1.66 3.33 5 0", ElmKind::Schmitt),
            (
                "183 96 48 160 48 0 0.5 1.66 3.33 5 0",
                ElmKind::InvertingSchmitt,
            ),
            ("212 32 32 128 32 0 2 3*(a-b)", ElmKind::Vcvs),
            ("213 32 32 128 32 0 2 a*b", ElmKind::Vccs),
            ("214 32 32 128 32 0 2 1000*a", ElmKind::Ccvs),
            ("215 32 32 128 32 0 2 2*a", ElmKind::Cccs),
            ("400 64 48 128 48 0 1", ElmKind::DarlingtonElm),
            ("401 96 64 176 64 0", ElmKind::Comparator),
            ("402 32 32 128 32 0", ElmKind::Ota),
            ("407 0 0 64 64 0", ElmKind::Optocoupler),
            ("409 96 64 176 64 0 0.6 0 0.0231 0", ElmKind::OpAmpReal),
            ("410 0 0 64 64 0 default", ElmKind::CustomComposite),
            (CRYSTAL_TEST_LINE, ElmKind::Crystal),
        ] {
            let s = sim(line);
            assert_eq!(first(&s).kind(), kind, "kind of {line}");
        }
    }

    #[test]
    fn every_type_dumps_idempotently() {
        for line in [
            "a 96 64 176 64 0",
            "a 96 64 176 64 0 15 -15 1e6 0 0 100000",
            "159 0 32 64 32 0",
            "159 0 32 64 32 0 20 1e10",
            "160 96 32 160 32 0",
            "179 32 32 96 32 0 1.0",
            "179 32 32 96 32 0 -1.0",
            "180 32 32 96 32 0 0.1 1e10",
            "182 96 48 160 48 0 0.5 1.66 3.33 5 0",
            "183 96 48 160 48 0 0.5 1.66 3.33 5 0",
            "212 32 32 128 32 0 2 3*(a-b)",
            "213 32 32 128 32 0 2 a*b",
            "214 32 32 128 32 0 2 1000*a",
            "215 32 32 128 32 0 2 2*a",
            "400 64 48 128 48 0 1",
            "401 96 64 176 64 0",
            "402 32 32 128 32 0",
            "407 0 0 64 64 0",
            "409 96 64 176 64 0 0.6 0 0.0231 0",
            "410 0 0 64 64 0 default",
            CRYSTAL_TEST_LINE,
        ] {
            assert_dump_round_trips(line);
        }
    }

    #[test]
    fn composite_dump_carries_its_children() {
        // The comparator's three children each save one token; on reload they
        // come back through `load_composite`'s token branch.
        let d = read_dump(&format!("{OPTS}\n401 96 64 176 64 0\n"));
        let line = d.lines().find(|l| l.starts_with("401 ")).unwrap();
        let toks: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(toks.len(), 6 + 3, "header plus one token per child: {line}");
        // And the children really are there.
        let s = sim(line);
        assert_eq!(first(&s).children().map(|c| c.len()), Some(3));
        assert_eq!(first(&s).post_count(), 3);
        // The model's remaining two nodes (the op-amp output and the switch's
        // ground) become internal nodes of the composite.
        assert_eq!(first(&s).internal_node_count(), 2);
        // ... and they survive another round trip.
        assert_dump_round_trips(line);
    }

    #[test]
    fn composite_nodes_are_numbered_in_insertion_order() {
        // The model mentions node 3 before node 1 and node 2, but the external
        // list decides the post order; everything else keeps model order. The
        // original iterated a HashMap here, which made the numbering (and so
        // the matrix row order) depend on the hash.
        let s = sim("401 96 64 176 64 0");
        let e = first(&s);
        let kids = e.children().unwrap();
        // The op-amp's posts are local nodes 0..2, the switch's 3..5 and the
        // ground's 6.
        assert_eq!(kids.len(), 3);
        assert_eq!(kids[0].post_count(), 3);
        assert_eq!(kids[1].post_count(), 3);
        assert_eq!(kids[2].post_count(), 1);
        // Repeated runs must agree exactly.
        for _ in 0..4 {
            let s2 = sim("401 96 64 176 64 0");
            let a: Vec<i32> = e.base().nodes.clone();
            let b: Vec<i32> = first(&s2).base().nodes.clone();
            assert_eq!(a, b);
        }
    }

    #[test]
    fn strip_internal_coords_matches_replace_first() {
        // The children are created at the origin, so the type token and the
        // four zero coordinates go away and the flags word leads.
        assert_eq!(
            strip_internal_coords("t 0 0 0 0 0 1 0 0 100 default"),
            "0 1 0 0 100 default"
        );
        assert_eq!(strip_internal_coords("g 0 0 0 0 0"), "0");
        // A number as the type token works too (nested composites).
        assert_eq!(strip_internal_coords("402 0 0 0 0 0 1 2"), "0 1 2");
        // Nothing to strip -> unchanged.
        assert_eq!(strip_internal_coords("no coords here"), "no coords here");
        // The leftmost match wins, exactly like replaceFirst.
        assert_eq!(
            strip_internal_coords("a 1 1 1 1 0 x 0 0 0 0 tail"),
            "a 1 1 1 1 0 tail"
        );
    }

    // ---- controlled sources ------------------------------------------

    #[test]
    fn vcvs_default_expression_is_not_reparsed() {
        // Deliberate: VCVSElm's constructor replaces the expression *string*
        // without re-parsing it, so a freshly created part still uses the VCCS
        // default. A reloaded part uses the string from the file.
        let mut e = VcvsElm::new(0, 0);
        assert_eq!(e.v.expr_string, "2*(a-b)");
        e.v.expr_state.values[0] = 1.0;
        e.v.expr_state.values[1] = 0.0;
        let v = e.v.expr.as_mut().unwrap().eval(&mut e.v.expr_state);
        assert_close_test(v, 0.1, 1e-12);

        let s = sim("212 32 32 128 32 0 2 2*(a-b)");
        let printed = s.elms[0].edit_info(0).unwrap().text_value().unwrap();
        assert_eq!(printed, "2*(a-b)");
    }

    #[test]
    fn vcvs_output_pin_owns_the_voltage_source() {
        let s = sim("212 32 32 128 32 0 2 3*(a-b)");
        let e = first(&s);
        assert_eq!(e.voltage_source_count(), 1);
        let pin = e.pin_info(2).expect("output pin");
        assert!(pin.output, "V+ is an output");
        assert_eq!(pin.label, "V+");
        assert!(!e.pin_info(3).unwrap().output);
        assert_eq!(e.pin_info(3).unwrap().label, "V-");
    }

    #[test]
    fn vccs_has_no_output_pins() {
        let s = sim("213 32 32 128 32 0 2 a*b");
        let e = first(&s);
        assert_eq!(e.voltage_source_count(), 0);
        assert!(!e.pin_info(2).unwrap().output);
        assert_eq!(e.pin_info(2).unwrap().label, "C+");
        assert!(e.has_current_output());
    }

    #[test]
    fn cccs_senses_with_one_source_per_pair() {
        let s = sim("215 32 32 128 32 0 4 2*a");
        let e = first(&s);
        // inputCount/2 sense sources, no output source.
        assert_eq!(e.voltage_source_count(), 2);
        assert_eq!(e.post_count(), 6);
        assert!(e.pin_info(1).unwrap().output);
        assert!(!e.pin_info(0).unwrap().output);
        assert_eq!(e.pin_info(4).unwrap().label, "O+");
    }

    #[test]
    fn ccvs_adds_one_output_source() {
        let s = sim("214 32 32 128 32 0 4 1000*a");
        let e = first(&s);
        assert_eq!(e.voltage_source_count(), 3);
        assert_eq!(e.post_count(), 6);
    }

    #[test]
    fn spice_ccvs_and_cccs_omit_internal_sense_sources() {
        let ccvs = sim("214 32 32 128 32 2 4 1000*a");
        assert_eq!(first(&ccvs).voltage_source_count(), 1);
        let cccs = sim("215 32 32 128 32 2 4 2*a");
        assert_eq!(first(&cccs).voltage_source_count(), 0);
    }

    #[test]
    fn spice_ccvs_borrows_sibling_voltage_source() {
        // Place a SPICE-style CCVS (flags=2, 2 inputs, expr="200*a") and read
        // its exact post coordinates so we can wire a 10 V VoltageElm directly
        // across A+ (node 1) and A- (node 0). Without SPICE mode this would
        // stamp a second 0 V source in parallel with the 10 V source and stop
        // with a voltage-source loop error.
        let probe = sim("214 160 64 256 64 2 2 200*a");
        let a_plus = probe.elms[0].post(0);
        let a_minus = probe.elms[0].post(1);
        let v_plus = probe.elms[0].post(2);
        let v_minus = probe.elms[0].post(3);

        // 10 V DC source with post 0 at A- (ground) and post 1 at A+, driving a
        // 1 kΩ load resistor -> I = +10 mA through the source.
        // Expected CCVS output: V(V+) - V(V-) = 200 * 0.01 A = 2.0 V,
        // driving a 1 kΩ output load -> I_out = 2 mA.
        let text = format!(
            "214 160 64 256 64 2 2 200*a\n\
             v {} {} {} {} 0 0 40 10 0 0 0.5\n\
             r {} {} {} {} 0 1000\n\
             g {} {} {} {} 0\n\
             r {} {} {} {} 0 1000\n\
             g {} {} {} {} 0\n",
            a_minus.x,
            a_minus.y,
            a_plus.x,
            a_plus.y,
            a_plus.x,
            a_plus.y,
            a_minus.x,
            a_minus.y,
            a_minus.x,
            a_minus.y,
            a_minus.x,
            a_minus.y + 32,
            v_plus.x,
            v_plus.y,
            v_minus.x,
            v_minus.y,
            v_minus.x,
            v_minus.y,
            v_minus.x,
            v_minus.y + 32,
        );
        let mut s = sim(&text);
        s.analyze_circuit();
        s.run_circuit(20);
        assert!(
            s.st.stop_message.is_none(),
            "unexpected stop: {:?}",
            s.st.stop_message
        );
        // Output voltage across V+ and V- is 200 * 0.01 A = 2.0 V.
        let v_out = s.elms[0].base().volts[2] - s.elms[0].base().volts[3];
        assert_close_test(v_out, 2.0, 1e-5);
        // Output current into V+ node through 1 kΩ load is 2 mA (magnitude).
        assert_close_test(s.elms[0].get_current_into_node(2).abs(), 0.002, 1e-6);
    }

    #[test]
    fn spice_cccs_borrows_sibling_voltage_source() {
        let probe = sim("215 160 64 256 64 2 2 3*a");
        let a_plus = probe.elms[0].post(0);
        let a_minus = probe.elms[0].post(1);
        let o_plus = probe.elms[0].post(2);
        let o_minus = probe.elms[0].post(3);

        // 10 V source into 1 kΩ -> I = +10 mA.
        // CCCS with expr = "3*a" outputs 30 mA into a 1 kΩ load -> 30 V.
        let text = format!(
            "215 160 64 256 64 2 2 3*a\n\
             v {} {} {} {} 0 0 40 10 0 0 0.5\n\
             r {} {} {} {} 0 1000\n\
             g {} {} {} {} 0\n\
             r {} {} {} {} 0 1000\n\
             g {} {} {} {} 0\n",
            a_minus.x,
            a_minus.y,
            a_plus.x,
            a_plus.y,
            a_plus.x,
            a_plus.y,
            a_minus.x,
            a_minus.y,
            a_minus.x,
            a_minus.y,
            a_minus.x,
            a_minus.y + 32,
            o_plus.x,
            o_plus.y,
            o_minus.x,
            o_minus.y,
            o_minus.x,
            o_minus.y,
            o_minus.x,
            o_minus.y + 32,
        );
        let mut s = sim(&text);
        s.analyze_circuit();
        s.run_circuit(20);
        assert!(
            s.st.stop_message.is_none(),
            "unexpected stop: {:?}",
            s.st.stop_message
        );
        let v_out = s.elms[0].base().volts[2] - s.elms[0].base().volts[3];
        assert_close_test(v_out, 30.0, 1e-4);
    }

    #[test]
    fn spice_cccs_inside_composite_borrows_sibling_voltage_source() {
        // Build a 4-port CustomCompositeModel containing a 0 V VoltageElm
        // across external nodes 2 (A-, post 0) and 1 (A+, post 1), plus a
        // SPICE-style CCCS (flags=2, 2 inputs, expr="4*a") across nodes
        // 1, 2, 3, 4. `CompositeElm::stamp` must call `set_parent_list` on its
        // children so the CCCS borrows the sibling VoltageElm's source.
        let model = ". SpiceCccsSub 0 2 2 4 \
                     ap 1 0 2 am 2 1 2 op 3 0 3 om 4 1 3 \
                     VoltageElm\\s2\\s1\\rCCCSElm\\s1\\s2\\s3\\s4 \
                     0\\\\s0\\\\s40\\\\s0\\\\s0\\\\s0\\\\s0.5\\s2\\\\s2\\\\s4*a";
        let comp_line = "410 160 64 256 64 1 SpiceCccsSub 0\\s0\\s40\\s0\\s0\\s0\\s0.5 2\\s2\\s4*a";
        let probe = sim(&format!("{model}\n{comp_line}"));
        assert_eq!(probe.elms[0].post_count(), 4);
        assert_eq!(probe.elms[0].voltage_source_count(), 1);
        let p0 = probe.elms[0].post(0); // A+
        let p1 = probe.elms[0].post(1); // A-
        let p2 = probe.elms[0].post(2); // O+
        let p3 = probe.elms[0].post(3); // O-

        // Drive A+ from 10 V through 1 kΩ, with A- grounded:
        // current enters A+ (VoltageElm post 1) and exits A- (post 0), so
        // I_vs = -10 mA -> CCCS outputs -40 mA into 1 kΩ load -> -40 V.
        let text = format!(
            "{model}\n\
             {comp_line}\n\
             v {} {} {} {} 0 0 40 10 0 0 0.5\n\
             r {} {} {} {} 0 1000\n\
             g {} {} {} {} 0\n\
             r {} {} {} {} 0 1000\n\
             g {} {} {} {} 0\n",
            p1.x,
            p1.y,
            p1.x - 64,
            p1.y,
            p1.x - 64,
            p1.y,
            p0.x,
            p0.y,
            p1.x,
            p1.y,
            p1.x,
            p1.y + 32,
            p2.x,
            p2.y,
            p3.x,
            p3.y,
            p3.x,
            p3.y,
            p3.x,
            p3.y + 32,
        );
        let mut s = sim(&text);
        s.analyze_circuit();
        s.run_circuit(20);
        assert!(
            s.st.stop_message.is_none(),
            "unexpected stop: {:?}",
            s.st.stop_message
        );
        let v_out = s.elms[0].base().volts[2] - s.elms[0].base().volts[3];
        assert_close_test(v_out, -40.0, 1e-4);
    }

    #[test]
    fn spice_ccvs_with_missing_sibling_does_not_panic() {
        let probe = sim("214 160 64 256 64 2 2 200*a");
        let a_plus = probe.elms[0].post(0);
        let a_minus = probe.elms[0].post(1);
        let v_plus = probe.elms[0].post(2);
        let v_minus = probe.elms[0].post(3);

        // No sibling VoltageElm across A+/A-; only resistors and grounds.
        let text = format!(
            "214 160 64 256 64 2 2 200*a\n\
             r {} {} {} {} 0 1000\n\
             g {} {} {} {} 0\n\
             r {} {} {} {} 0 1000\n\
             g {} {} {} {} 0\n",
            a_plus.x,
            a_plus.y,
            a_minus.x,
            a_minus.y,
            a_minus.x,
            a_minus.y,
            a_minus.x,
            a_minus.y + 32,
            v_plus.x,
            v_plus.y,
            v_minus.x,
            v_minus.y,
            v_minus.x,
            v_minus.y,
            v_minus.x,
            v_minus.y + 32,
        );
        let mut s = sim(&text);
        s.analyze_circuit();
        s.run_circuit(10);
        assert!(s.st.stop_message.is_none());
        let v_out = s.elms[0].base().volts[2] - s.elms[0].base().volts[3];
        assert_close_test(v_out, 0.0, 1e-6);
    }

    #[test]
    fn cccs_input_count_must_stay_even() {
        let mut s = sim("215 32 32 128 32 0 2 2*a");
        let mut st = State::default();
        // An odd count is rejected...
        s.elms[0].set_edit_value(1, &EditInfo::text("# of Inputs", 3.0), &mut st);
        assert_eq!(s.elms[0].edit_info(1).unwrap().value, 2.0);
        // ... and an even one is taken.
        s.elms[0].set_edit_value(1, &EditInfo::text("# of Inputs", 4.0), &mut st);
        assert_eq!(s.elms[0].edit_info(1).unwrap().value, 4.0);
        assert_eq!(s.elms[0].voltage_source_count(), 2);
    }

    #[test]
    fn vccs_expression_round_trips_through_the_edit_contract() {
        let mut s = sim("213 32 32 128 32 0 2 a*b");
        let mut st = State::default();
        let ei = EditInfo {
            text: Some("a+b".to_string()),
            ..EditInfo::text("Output Function", 0.0)
        };
        s.elms[0].set_edit_value(0, &ei, &mut st);
        assert_eq!(s.elms[0].edit_info(0).unwrap().text_value().unwrap(), "a+b");
        // The new expression is parsed, so it evaluates as typed.
        let mut vals = ExprState::new();
        vals.values[0] = 1.0;
        vals.values[1] = 2.0;
        let mut parsed = Expr::parse("a+b").unwrap();
        assert_close_test(parsed.eval(&mut vals), 3.0, 1e-12);
    }

    // ---- op-amps ------------------------------------------------------

    #[test]
    fn opamp_edit_fields_round_trip() {
        let mut s = sim("a 96 64 176 64 0");
        let mut st = State::default();
        for (idx, value) in [(0usize, 12.0), (1, -12.0), (2, 5000.0)] {
            s.elms[0].set_edit_value(idx, &EditInfo::text("", value), &mut st);
            assert_close_test(s.elms[0].edit_info(idx).unwrap().value, value, 1e-12);
        }
        // The rows are named as in the original.
        assert_eq!(s.elms[0].edit_info(0).unwrap().name, "Max Output (V)");
        assert_eq!(s.elms[0].edit_info(1).unwrap().name, "Min Output (V)");
        assert_eq!(s.elms[0].edit_info(2).unwrap().name, "Gain");
        assert!(s.elms[0].edit_info(3).is_none());
    }

    #[test]
    fn opamp_gain_must_be_positive() {
        let mut s = sim("a 96 64 176 64 0");
        let mut st = State::default();
        s.elms[0].set_edit_value(2, &EditInfo::text("", 1234.0), &mut st);
        assert_close_test(s.elms[0].edit_info(2).unwrap().value, 1234.0, 1e-12);
        // `setEditValue` guards `ei.value > 0`, so this is ignored.
        s.elms[0].set_edit_value(2, &EditInfo::text("", -5.0), &mut st);
        assert_close_test(s.elms[0].edit_info(2).unwrap().value, 1234.0, 1e-12);
    }

    #[test]
    fn opamp_saturates_rather_than_growing() {
        let mut e = OpAmpElm::new(0, 0, false, 16);
        e.base.nodes = vec![1, 2, 3];
        e.base.volts = vec![-5.0, 5.0, 0.0];
        e.base.volt_source = 0;
        let mut st = state_for(3, 3);
        e.do_step(&mut st);
        // The op-amp drives its output towards maxOut (15 V), not to gain*vd.
        let driven = st.right_side[2];
        assert!(
            (14.9..=15.0).contains(&driven),
            "saturated output should be ~15 V, got {driven}"
        );
        // Push it the other way: the output must fall to minOut.
        let mut e = OpAmpElm::new(0, 0, false, 16);
        e.base.nodes = vec![1, 2, 3];
        e.base.volts = vec![5.0, -5.0, 0.0];
        e.base.volt_source = 0;
        let mut st = state_for(3, 3);
        e.do_step(&mut st);
        let driven = st.right_side[2];
        assert!(
            (-15.0..=-14.9).contains(&driven),
            "saturated output should be ~-15 V, got {driven}"
        );
    }

    #[test]
    fn opamp_swap_flag_changes_the_pin_positions() {
        let a = sim("a 96 64 176 64 0");
        let b = sim("a 96 64 176 64 1");
        let pa = a.elms[0].post(0);
        let pb = b.elms[0].post(0);
        assert_ne!(pa, pb, "the swap flag flips the inputs");
        assert_eq!(a.elms[0].post(2), b.elms[0].post(2));
    }

    #[test]
    fn opamp_kind_is_the_plain_one_for_a_swap_flag() {
        // `createCe` always built OpAmpElm; OpAmpSwapElm only exists in the
        // element menu, and both dump as 'a'.
        let s = sim("a 96 64 176 64 1");
        assert_eq!(first(&s).kind(), ElmKind::OpAmp);
        assert_eq!(first(&s).dump_type(), 'a' as i32);
        let mut models = ModelStore::new();
        let e = construct_element("OpAmpSwapElm", 0, 0, &mut models).unwrap();
        assert_eq!(e.kind(), ElmKind::OpAmpSwap);
    }

    // ---- switches and Schmitt triggers --------------------------------

    #[test]
    fn analog_switch_picks_its_resistance_from_the_control() {
        let mut e = AnalogSwitchElm::new(0, 0);
        e.base.nodes = vec![1, 2, 3];
        e.base.volts = vec![0.0, 0.0, 5.0];
        let mut st = state_for(3, 3);
        e.do_step(&mut st);
        assert!(!e.open, "a high control closes the switch");
        assert_close_test(e.resistance, e.r_on, 1e-12);

        e.base.volts[2] = 1.0;
        let mut st = state_for(3, 3);
        e.do_step(&mut st);
        assert!(e.open);
        assert_close_test(e.resistance, e.r_off, 1e-12);
    }

    #[test]
    fn analog_switch_invert_flag_swaps_the_sense() {
        let mut e = AnalogSwitchElm::new(0, 0);
        e.base.nodes = vec![1, 2, 3];
        e.base.volts = vec![0.0, 0.0, 5.0];
        e.base.flags = ANALOG_SWITCH_FLAG_INVERT;
        let mut st = state_for(3, 3);
        e.do_step(&mut st);
        assert!(e.open, "normally closed opens when the control is high");
    }

    #[test]
    fn analog_switch_edits_round_trip_and_guard_against_zero() {
        let mut s = sim("159 0 32 64 32 0");
        let mut st = State::default();
        assert!(!s.elms[0].edit_info(0).unwrap().checked());
        s.elms[0].set_edit_value(0, &EditInfo::checkbox("", 0.0, true), &mut st);
        assert!(s.elms[0].edit_info(0).unwrap().checked());
        s.elms[0].set_edit_value(1, &EditInfo::text("", 5.0), &mut st);
        assert_close_test(s.elms[0].edit_info(1).unwrap().value, 5.0, 1e-12);
        // Zero is refused.
        s.elms[0].set_edit_value(1, &EditInfo::text("", 0.0), &mut st);
        assert_close_test(s.elms[0].edit_info(1).unwrap().value, 5.0, 1e-12);
        s.elms[0].set_edit_value(2, &EditInfo::text("", 1e9), &mut st);
        assert_close_test(s.elms[0].edit_info(2).unwrap().value, 1e9, 1e-15);
    }

    #[test]
    fn inverting_schmitt_hysteresis_is_ordered_and_drives_the_output() {
        let mut e = InvertingSchmittElm::new(0, 0);
        assert!(e.lower_trigger < e.upper_trigger);
        e.base.nodes = vec![1, 2];
        e.base.volts = vec![0.0, 0.0];
        e.base.volt_source = 0;

        // Below the lower threshold the output is driven to the high level.
        e.base.volts[0] = 1.0;
        let mut st = state_for(2, 2);
        e.do_step(&mut st);
        assert!(e.state);
        assert_close_test(st.right_side[1], e.logic_on_level, 1e-9);

        // Raise the input: still high until the upper threshold is crossed.
        e.base.volts[0] = 3.0;
        let mut st = state_for(2, 2);
        e.do_step(&mut st);
        assert!(e.state);
        assert_close_test(st.right_side[1], e.logic_on_level, 1e-9);

        e.base.volts[0] = 4.0;
        let mut st = state_for(2, 2);
        e.do_step(&mut st);
        assert!(!e.state);
        assert_close_test(st.right_side[1], e.logic_off_level, 1e-9);

        // And back down: it stays low until the lower threshold is crossed,
        // which is the hysteresis band.
        e.base.volts[0] = 2.0;
        let mut st = state_for(2, 2);
        e.do_step(&mut st);
        assert!(!e.state);
        assert_close_test(st.right_side[1], e.logic_off_level, 1e-9);
    }

    #[test]
    fn schmitt_edits_keep_the_thresholds_ordered() {
        let mut s = sim("183 96 48 160 48 0 0.5 1.66 3.33 5 0");
        let mut st = State::default();
        // Setting the lower threshold above the upper one swaps them.
        s.elms[0].set_edit_value(0, &EditInfo::text("", 4.0), &mut st);
        assert_close_test(s.elms[0].edit_info(0).unwrap().value, 3.33, 1e-9);
        assert_close_test(s.elms[0].edit_info(1).unwrap().value, 4.0, 1e-9);
        // The other way round.
        s.elms[0].set_edit_value(1, &EditInfo::text("", 1.0), &mut st);
        assert_close_test(s.elms[0].edit_info(0).unwrap().value, 1.0, 1e-9);
        assert_close_test(s.elms[0].edit_info(1).unwrap().value, 3.33, 1e-9);
        // Slew rate and levels are plain.
        s.elms[0].set_edit_value(2, &EditInfo::text("", 2.0), &mut st);
        s.elms[0].set_edit_value(3, &EditInfo::text("", 3.3), &mut st);
        s.elms[0].set_edit_value(4, &EditInfo::text("", 0.4), &mut st);
        assert_close_test(s.elms[0].edit_info(2).unwrap().value, 2.0, 1e-9);
        assert_close_test(s.elms[0].edit_info(3).unwrap().value, 3.3, 1e-9);
        assert_close_test(s.elms[0].edit_info(4).unwrap().value, 0.4, 1e-9);
    }

    #[test]
    fn schmitt_output_state_is_the_negated_one() {
        // `SchmittElm` drives `logicOffLevel` while its `state` flag is set and
        // `logicOnLevel` while it is clear — the opposite naming to the
        // inverting version. The observable rule is still "low input, low
        // output; high input, high output" with a hysteresis band.
        let mut e = SchmittElm::new(0, 0);
        e.trigger.base.nodes = vec![1, 2];
        e.trigger.base.volts = vec![0.0, 0.0];
        e.trigger.base.volt_source = 0;

        e.trigger.base.volts[0] = 0.0;
        let mut st = state_for(2, 2);
        e.do_step(&mut st);
        assert_close_test(st.right_side[1], 0.0, 1e-9);
        assert!(e.trigger.state);

        e.trigger.base.volts[0] = 4.0;
        let mut st = state_for(2, 2);
        e.do_step(&mut st);
        assert_close_test(st.right_side[1], 5.0, 1e-9);
        assert!(!e.trigger.state);

        // Between the thresholds it holds the level it had.
        e.trigger.base.volts[0] = 2.0;
        let mut st = state_for(2, 2);
        e.do_step(&mut st);
        assert_close_test(st.right_side[1], 5.0, 1e-9);
    }

    #[test]
    fn tri_state_opens_and_closes_on_the_control() {
        let mut e = TriStateElm::new(0, 0);
        e.base.nodes = vec![1, 2, 3, 4];
        e.base.volts = vec![5.0, 0.0, 5.0, 0.0];
        e.base.volt_source = 0;
        let mut st = state_for(4, 4);
        e.do_step(&mut st);
        assert!(!e.open);
        assert_close_test(e.resistance, e.r_on, 1e-12);
        // Controls high (volts[0] > 2.5) -> the internal source is 5 V.
        assert_close_test(st.right_side[3], 5.0, 1e-9);

        e.base.volts[2] = 0.0;
        let mut st = state_for(4, 4);
        e.do_step(&mut st);
        assert!(e.open);
        assert_close_test(e.resistance, e.r_off, 1e-12);
        // With a low input the internal source is 0 V.
        e.base.volts[0] = 0.0;
        let mut st = state_for(4, 4);
        e.do_step(&mut st);
        assert_close_test(st.right_side[3], 0.0, 1e-9);
    }

    // ---- composites ---------------------------------------------------

    #[test]
    fn comparator_children_are_wired_the_way_the_model_says() {
        let s = sim("401 96 64 176 64 0");
        let e = first(&s);
        let kids = e.children().unwrap();
        // The model's external nodes are {2, 1, 4}: post 0 is the op-amp's
        // node 2 (its `+` input) and post 1 is node 1 (its `-` input).
        assert_eq!(kids[0].kind(), ElmKind::OpAmp);
        assert_eq!(kids[1].kind(), ElmKind::AnalogSwitchElm);
        assert_eq!(kids[2].kind(), ElmKind::Ground);
        // The op-amp's output (its node 3) drives the switch's control.
        let opamp = kids[0].base().nodes.clone();
        let switch = kids[1].base().nodes.clone();
        assert_eq!(switch[2], opamp[2], "output to control");
        assert_eq!(switch[1], kids[2].base().nodes[0], "switch to ground");
        // Node 2 is the op-amp's `+` input and is the comparator's post 0.
        assert_eq!(opamp[1], e.get_node(0));
        // Node 1 is the op-amp's `-` input and is post 1.
        assert_eq!(opamp[0], e.get_node(1));
    }

    #[test]
    fn darlington_pnp_flag_selects_the_child_type() {
        // `400` is header, one token per child, then the polarity.
        let npn = sim("400 64 48 128 48 0 0_1_0_0_100 default 0_1_0_0_100 default 1");
        let pnp = sim("400 64 48 128 48 0 0_-1_0_0_100 default 0_-1_0_0_100 default -1");
        let n = npn.elms[0].children().unwrap();
        let p = pnp.elms[0].children().unwrap();
        assert_eq!(n.len(), 2);
        // The NPN children dump pnp = 1, the PNP ones pnp = -1.
        assert!(n[0].dump().contains(" 1 "), "{}", n[0].dump());
        assert!(p[0].dump().contains(" -1 "), "{}", p[0].dump());
        assert_eq!(n[0].kind(), ElmKind::Transistor);
    }

    #[test]
    fn optocoupler_sets_its_child_parameters() {
        let s = sim("407 0 0 64 64 0");
        let e = first(&s);
        let kids = e.children().unwrap();
        assert_eq!(kids.len(), 3);
        assert_eq!(kids[0].kind(), ElmKind::Diode);
        assert_eq!(kids[1].kind(), ElmKind::Cccs);
        assert_eq!(kids[2].kind(), ElmKind::Transistor);
        // The transistor's beta is set to 700 by the edit contract.
        assert_close_test(kids[2].edit_info(0).unwrap().value, 700.0, 1e-9);
        // And the CCCS carries the transfer curve from the app note.
        assert!(kids[1]
            .edit_info(0)
            .unwrap()
            .text_value()
            .unwrap()
            .starts_with("max(0,min(.0001, select(i-.003,"));
        // The optocoupler never saves its children.
        assert_eq!(
            e.dump().split_whitespace().count(),
            6,
            "header only: {}",
            e.dump()
        );
    }

    #[test]
    fn opamp_real_builds_the_741_and_reads_its_capacitor_back() {
        let s = sim("409 96 64 176 64 0 0.6 0 0.0231 0");
        let e = first(&s);
        let kids = e.children().unwrap();
        assert_eq!(kids.len(), 32, "the 741 model has 32 parts");
        assert_eq!(kids[20].kind(), ElmKind::Capacitor);
        assert_eq!(kids[21].kind(), ElmKind::Resistor);
        assert_eq!(kids[31].kind(), ElmKind::Resistor);
        // The slew rate sets the compensation capacitor: 30 pF at 0.6 V/us.
        assert_close_test(kids[20].edit_info(0).unwrap().value, 30e-12, 1e-9);
        // The output-stage resistances are divided by currentLimit/default.
        assert_close_test(kids[21].edit_info(0).unwrap().value, 50.0, 1e-9);
        // Q20's beta is scaled the same way.
        assert_close_test(kids[18].edit_info(0).unwrap().value, 100.0, 1e-9);
        // The rail-to-rail supply is not part of this model, so it has five
        // posts and no sixth.
        assert_eq!(e.post_count(), 5);
        // The stored capacitor voltage appears in the dump.
        // `initModel` sets FLAG_ESCAPE (bit 0) before the children are built,
        // exactly as the original does, so the saved flags word is 1.
        let d = e.dump();
        assert!(d.starts_with("409 96 64 176 64 1 "), "{d}");
        assert_eq!(d.split_whitespace().count(), 10);
    }

    #[test]
    fn opamp_real_capacitor_voltage_is_read_from_the_child_dump() {
        // A capacitor's save line is
        // `c x y x2 y2 flags capacitance voltdiff initialVoltage`, so field 7
        // is the stored voltage — the value `dump()` has to report.
        let mut c = CapacitorElm::new(0, 0);
        c.capacitance = 2e-6;
        c.voltdiff = 3.5;
        assert_close_test(child_dump_field(&c, 7), 3.5, 1e-12);
        assert_close_test(child_dump_field(&c, 6), 2e-6, 1e-18);
    }

    #[test]
    fn ota_reads_its_supply_voltages_back_from_the_rails() {
        // A freshly built OTA injects its -9 V / +9 V defaults into the two
        // rail children; the dump carries them, and the reload reads them back
        // out of the children (the original's undump path).
        let mut models = ModelStore::new();
        let fresh = construct_element("OTAElm", 0, 0, &mut models).unwrap();
        assert_eq!(fresh.post_count(), 5);
        let line = fresh.dump();
        assert!(line.starts_with("402 0 0 0 0 "));
        assert_eq!(
            line.split_whitespace().count(),
            6 + 18,
            "header plus one token per child"
        );

        let s = sim(&line);
        let e = first(&s);
        let kids = e.children().unwrap();
        assert_eq!(kids.len(), 18);
        assert_eq!(kids[0].kind(), ElmKind::Rail);
        assert_close_test(kids[0].edit_info(0).unwrap().value, -9.0, 1e-9);
        assert_close_test(kids[1].edit_info(0).unwrap().value, 9.0, 1e-9);
        assert_eq!(e.post_count(), 5);
        assert_dump_round_trips(&line);

        // A line without the children falls back to the rails' own defaults,
        // exactly as the original does.
        let bare = sim("402 32 32 128 32 0");
        let kids = bare.elms[0].children().unwrap();
        assert_close_test(kids[0].edit_info(0).unwrap().value, 5.0, 1e-9);
    }

    #[test]
    fn ota_supply_edit_updates_the_rail_children() {
        let mut s = sim("402 32 32 128 32 0");
        let mut st = State::default();
        s.elms[0].set_edit_value(0, &EditInfo::text("", 12.0), &mut st);
        s.elms[0].set_edit_value(1, &EditInfo::text("", -12.0), &mut st);
        let kids = s.elms[0].children().unwrap();
        assert_close_test(kids[0].edit_info(0).unwrap().value, -12.0, 1e-9);
        assert_close_test(kids[1].edit_info(0).unwrap().value, 12.0, 1e-9);
        assert_close_test(s.elms[0].edit_info(0).unwrap().value, 12.0, 1e-9);
    }

    #[test]
    fn custom_composite_without_a_model_is_empty_but_stable() {
        let s = sim("410 0 0 64 64 0 default");
        let e = first(&s);
        assert_eq!(e.kind(), ElmKind::CustomComposite);
        assert_eq!(e.post_count(), 0);
        assert_eq!(e.children().map(|c| c.len()), Some(0));
        assert_dump_round_trips("410 0 0 64 64 0 default");
    }

    #[test]
    fn custom_composite_expands_a_model() {
        // `. name flags sizeX sizeY extCount  (name node pos side)*  nodeList  elmDump`
        // The netlist is one resistor from external node 2 to ground, and the
        // child dumps are the escaped save lines: `0\s1000` for the resistor.
        let model =
            ". sub 0 4 2 2 a 2 0 2 b 1 0 2 ResistorElm\\s1\\s2\\rGroundElm\\s1 0\\\\s1000\\s0";
        let text = format!("{OPTS}\n{model}\n410 0 0 64 64 0 sub\n");
        let mut s = Simulator::new();
        read_circuit(&mut s, &text, RC_NO_CENTER);
        let e = first(&s);
        assert_eq!(e.kind(), ElmKind::CustomComposite);
        assert_eq!(e.post_count(), 2);
        assert_eq!(e.children().map(|c| c.len()), Some(2));
        assert_eq!(e.children().unwrap()[0].kind(), ElmKind::Resistor);
        assert_eq!(e.children().unwrap()[1].kind(), ElmKind::Ground);
        // Both posts are wired to the resistor.
        let kids = e.children().unwrap();
        assert_eq!(kids[0].base().nodes[0], e.get_node(0));
        // The model is saved with the element and the whole thing round trips.
        let d1 = dump_circuit(&s);
        assert!(d1.contains(". sub "), "{d1}");
        let d2 = read_dump(&d1);
        assert_eq!(d1, d2);
    }

    #[test]
    fn composite_ground_and_connection_queries_use_the_model() {
        let s = sim("401 96 64 176 64 0");
        let e = first(&s);
        // The comparator overrides getConnection to false and inherits the
        // composite's ground test, which sees the model's GroundElm.
        assert!(!e.connection(0, 1));
        // Post 2 reaches the model's ground through the switch, so it must
        // report a ground connection.
        assert!(e.has_ground_connection(2));
    }

    #[test]
    fn composite_current_into_node_sums_its_children() {
        let s = sim("401 96 64 176 64 0");
        let e = first(&s);
        // Every child is at rest, so every post reports zero.
        for p in 0..e.post_count() {
            assert_close_test(e.get_current_into_node(p), 0.0, 1e-18);
        }
    }

    #[test]
    fn cc2_gain_is_dumped_and_its_neg_variant_is_the_menu_only_class() {
        assert_dump_round_trips("179 32 32 96 32 0 1.0");
        assert_dump_round_trips("179 32 32 96 32 0 -1.0");
        let mut models = ModelStore::new();
        let neg = construct_element("CC2NegElm", 0, 0, &mut models).unwrap();
        assert_eq!(neg.kind(), ElmKind::Cc2Neg);
        // It dumps as a plain 179, exactly as the original did.
        assert_eq!(neg.dump_type(), 179);
        assert!(neg.dump().ends_with(" -1"), "{}", neg.dump());
        // The X pin owns the conveyor's single voltage source.
        assert_eq!(neg.voltage_source_count(), 1);
        assert!(neg.pin_info(0).unwrap().output);
        assert!(!neg.pin_info(1).unwrap().output);
    }

    /// A 412 line carrying the four children at the constructor's defaults:
    /// holder capacitor, motional capacitor, inductor, resistor.
    const CRYSTAL_TEST_LINE: &str = "412 0 0 0 128 1 \
        0\\s28.7e-12\\s0\\s0 0\\s0.1e-12\\s0\\s0 0\\s0.0025\\s0 0\\s6.4";

    #[test]
    fn crystal_is_a_composite_with_four_children() {
        let s = sim(&format!("{OPTS}\n{CRYSTAL_TEST_LINE}\n"));
        let e = first(&s);
        assert_eq!(e.post_count(), 2);
        assert_eq!(
            e.internal_node_count(),
            2,
            "the motional branch's two inner nodes"
        );
        assert_eq!(e.voltage_source_count(), 0);
        assert_eq!(e.children().map(|c| c.len()), Some(4));
        // `CrystalElm.canViewInScope()` is the one composite that says yes.
        assert!(e.can_view_in_scope());
        // The holder capacitance sits straight across the two posts, and
        // `CircuitElm.getConnection` counts a capacitor as a connection, so the
        // composite's walk finds one — exactly as in the original.
        assert!(e.connection(0, 1));
        for (row, value) in [(0, 28.7e-12), (1, 0.1e-12), (2, 2.5e-3), (3, 6.4)] {
            let ei = e.edit_info(row).expect("crystal edit row");
            assert_close_test(ei.value, value, 1e-18);
        }
        assert!(e.edit_info(4).is_none());
    }

    #[test]
    fn crystal_undump_reads_its_parameters_back_from_the_children() {
        // The values only exist in the children's tokens; the parameter rows
        // have to report them.
        let line = "412 0 0 0 128 1 \
            0\\s1.5e-11\\s0\\s0 0\\s4e-13\\s0\\s0 0\\s0.01\\s0 0\\s25";
        let s = sim(&format!("{OPTS}\n{line}\n"));
        let e = first(&s);
        for (row, value) in [(0, 1.5e-11), (1, 4e-13), (2, 0.01), (3, 25.0)] {
            assert_close_test(e.edit_info(row).unwrap().value, value, 1e-18);
        }
    }

    #[test]
    fn crystal_edit_reaches_the_children() {
        let mut s = sim(&format!("{OPTS}\n{CRYSTAL_TEST_LINE}\n"));
        let mut st = State::default();
        let mut ei = s.elms[0].edit_info(1).unwrap();
        ei.value = 0.4e-12;
        s.elms[0].set_edit_value(1, &ei, &mut st);
        assert_close_test(s.elms[0].edit_info(1).unwrap().value, 0.4e-12, 1e-18);
        let children: Vec<f64> = s.elms[0]
            .children()
            .expect("a crystal is a composite")
            .iter()
            .map(|c| c.edit_info(0).expect("child value row").value)
            .collect();
        assert_close_test(children[0], 28.7e-12, 1e-18);
        assert_close_test(children[1], 0.4e-12, 1e-18);
        assert_close_test(children[2], 2.5e-3, 1e-18);
        assert_close_test(children[3], 6.4, 1e-18);

        // Every row rejects a non-positive value, as the original did.
        let before = s.elms[0].dump();
        for row in 0..4 {
            let mut ei = s.elms[0].edit_info(row).unwrap();
            ei.value = 0.0;
            s.elms[0].set_edit_value(row, &ei, &mut st);
        }
        assert_eq!(s.elms[0].dump(), before, "zero is rejected everywhere");
    }

    /// `assert_close` lives in the test harness, which a lib test cannot use.
    #[track_caller]
    fn assert_close_test(actual: f64, expected: f64, tol: f64) {
        assert!(
            (actual - expected).abs() <= tol,
            "expected {expected} +- {tol}, got {actual}"
        );
    }
}

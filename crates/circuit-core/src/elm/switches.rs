// SPDX-License-Identifier: GPL-2.0-or-later
//! Switches and digital inputs/outputs — a port of CircuitJS1's `SwitchElm`,
//! `Switch2Elm`, `LogicInputElm` and `LogicOutputElm`
//! (Copyright (C) Paul Falstad and Iain Sharp).

use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{draw_thick_line, Elm, ElmKind};
use crate::geom::{interp_point, Point};
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

/// `SwitchElm` — an SPST switch.
pub struct SwitchElm {
    pub base: crate::elm::Base,
    pub momentary: bool,
    /// 0 == closed, 1 == open.
    pub position: i32,
    pub pos_count: i32,
}

/// Shared body of the `SwitchElm` undump, which behaved differently for
/// `LogicInputElm` only because of `instanceof`.
fn undump_switch_state(
    toks: &mut Tokens,
    is_logic_input: bool,
    momentary: &mut bool,
    position: &mut i32,
) -> bool {
    let str_ = match toks.next() {
        Some(s) => s,
        None => return false,
    };
    if str_ == "true" {
        *position = if is_logic_input { 0 } else { 1 };
    } else if str_ == "false" {
        *position = if is_logic_input { 1 } else { 0 };
    } else {
        *position = str_.parse().unwrap_or(0);
    }
    *momentary = toks.next().map(|s| s == "true").unwrap_or(false);
    true
}

impl SwitchElm {
    pub fn new(x: i32, y: i32) -> Self {
        SwitchElm {
            base: crate::elm::Base::at(x, y),
            momentary: false,
            position: 0,
            pos_count: 2,
        }
    }

    pub fn new_momentary(x: i32, y: i32, mm: bool) -> Self {
        SwitchElm {
            base: crate::elm::Base::at(x, y),
            momentary: mm,
            position: if mm { 1 } else { 0 },
            pos_count: 2,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let mut position = 0;
        let mut momentary = false;
        undump_switch_state(toks, false, &mut momentary, &mut position);
        Some(SwitchElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            momentary,
            position,
            pos_count: 2,
        })
    }

    pub fn toggle(&mut self) {
        self.position += 1;
        if self.position >= self.pos_count {
            self.position = 0;
        }
    }
}

impl Elm for SwitchElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Switch
    }
    fn dump_type(&self) -> i32 {
        's' as i32
    }

    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.dump_base(),
            self.position,
            if self.momentary { "true" } else { "false" }
        )
    }

    fn set_points(&mut self) {
        self.base_set_points();
        self.calc_leads(32);
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        self.position == 0
    }

    fn is_wire(&self) -> bool {
        self.position == 0
    }

    fn voltage_source_count(&self) -> usize {
        if self.position == 1 {
            0
        } else {
            1
        }
    }

    fn stamp(&mut self, st: &mut State) {
        if self.position == 0 {
            let (n0, n1) = (self.base.nodes[0], self.base.nodes[1]);
            st.stamp_voltage_source(n0, n1, self.base.volt_source as usize, 0.0);
        }
    }

    fn calculate_current(&mut self, _st: &mut State) {
        if self.position == 1 {
            self.base.current = 0.0;
        }
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = if self.momentary {
            "push switch (SPST)"
        } else {
            "switch (SPST)"
        }
        .to_string();
        if self.position == 1 {
            arr[1] = "open".to_string();
            arr[2] = format!("Vd = {}", units::get_voltage_dtext(self.get_voltage_diff()));
        } else {
            arr[1] = "closed".to_string();
            arr[2] = format!("V = {}", units::get_voltage_text(self.base.volts[0]));
            arr[3] = format!("I = {}", units::get_current_dtext(self.get_current()));
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        const OPENHS: i32 = 16;
        let hs1 = if self.position == 1 { 0 } else { 2 };
        let hs2 = if self.position == 1 { OPENHS } else { 2 };
        let (point1, point2, lead1, lead2) = (
            self.base.point1,
            self.base.point2,
            self.base.lead1,
            self.base.lead2,
        );
        self.set_bbox_pts(point1, point2, OPENHS as f64);
        self.draw2leads(d, ctx);
        if self.position == 0 {
            self.do_dots(d, ctx);
        }
        if !self.needs_highlight(ctx) {
            let c = ctx.s.white_color.clone();
            d.set_color(&c);
        }
        let ps = crate::geom::interp_point_offset(lead1, lead2, 0.0, hs1 as f64);
        let ps2 = crate::geom::interp_point_offset(lead1, lead2, 1.0, hs2 as f64);
        draw_thick_line(d, ps, ps2);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n != 0 {
            return None;
        }
        Some(crate::elm::EditInfo::checkbox(
            "Momentary Switch",
            0.0,
            self.momentary,
        ))
    }

    fn set_edit_value(&mut self, _n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        self.momentary = ei.checked();
    }

    fn shortcut(&self) -> char {
        's'
    }

    /// The GUI flips a switch by clicking its lever, so the inherent `toggle`
    /// has to be reachable through `dyn Elm`.
    fn toggle(&mut self) {
        SwitchElm::toggle(self);
    }

    fn momentary(&self) -> bool {
        self.momentary
    }

    /// Port of `SwitchElm.getSwitchRect`: the lever sweeps off to one side, so
    /// the clickable area is the union of both leads and the open position.
    ///
    /// Java unions zero-sized `Rectangle(Point)`s, so the result spans the
    /// points without the usual `+1` that `setBbox` applies.
    fn switch_rect(&self) -> crate::geom::Rect {
        let b = &self.base;
        let p = crate::geom::interp_point_offset(b.lead1, b.lead2, 0.0, OPENHS as f64);
        crate::geom::Rect::new(b.lead1.x, b.lead1.y, 0, 0)
            .union(&crate::geom::Rect::new(b.lead2.x, b.lead2.y, 0, 0))
            .union(&crate::geom::Rect::new(p.x, p.y, 0, 0))
    }

    fn display_name(&self) -> String {
        if self.momentary {
            "push switch (SPST)".to_string()
        } else {
            "switch (SPST)".to_string()
        }
    }
}

/// Vertical offset of a switch's open position, matching `SwitchElm.openhs`.
pub const OPENHS: i32 = 16;

/// `Switch2Elm` — an SPDT switch.
pub struct Switch2Elm {
    pub sw: SwitchElm,
    pub link: i32,
    pub throw_count: i32,
    pub swposts: Vec<Point>,
    pub swpoles: Vec<Point>,
}

const SW2_FLAG_CENTER_OFF: i32 = 1;

impl Switch2Elm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = Switch2Elm {
            sw: SwitchElm::new_momentary(x, y, false),
            link: 0,
            throw_count: 2,
            swposts: Vec::new(),
            swpoles: Vec::new(),
        };
        e.sw.base.no_diagonal = true;
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let sw = SwitchElm::undump(x1, y1, x2, y2, f, toks)?;
        let link = toks.next_i32()?;
        let throw_count = toks.next_i32().unwrap_or(2);
        let mut e = Switch2Elm {
            sw,
            link,
            throw_count,
            swposts: Vec::new(),
            swpoles: Vec::new(),
        };
        e.sw.base.no_diagonal = true;
        Some(e)
    }

    fn has_center_off(&self) -> bool {
        self.sw.base.flags & SW2_FLAG_CENTER_OFF != 0
    }
}

impl Elm for Switch2Elm {
    fn base(&self) -> &crate::elm::Base {
        &self.sw.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.sw.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Switch2
    }
    fn dump_type(&self) -> i32 {
        'S' as i32
    }

    fn dump(&self) -> String {
        // `super.dump()` in the original reached `CircuitElm.dump`, which
        // dispatches on the *overridden* getDumpType — hence 'S' here even
        // though the base fields come from SwitchElm.
        let b = &self.sw.base;
        format!(
            "S {} {} {} {} {} {} {} {} {}",
            b.x,
            b.y,
            b.x2,
            b.y2,
            b.flags,
            self.sw.position,
            if self.sw.momentary { "true" } else { "false" },
            self.link,
            self.throw_count
        )
    }

    fn post_count(&self) -> usize {
        1 + self.throw_count as usize
    }

    fn post(&self, n: usize) -> Point {
        if n == 0 {
            self.base().point1
        } else {
            self.swposts
                .get(n - 1)
                .copied()
                .unwrap_or(self.base().point2)
        }
    }

    fn set_points(&mut self) {
        self.sw.base_set_points();
        self.sw.calc_leads(32);
        let tc = self.throw_count as usize;
        let openhs = 16;
        self.swposts = Vec::with_capacity(tc);
        self.swpoles = Vec::with_capacity(2 + tc);
        let (lead1, lead2) = (self.sw.base.lead1, self.sw.base.lead2);
        let (point1, point2) = (self.sw.base.point1, self.sw.base.point2);
        for i in 0..tc {
            let mut hs = -openhs * (i as i32 - (self.throw_count - 1) / 2);
            if self.throw_count == 2 && i == 0 {
                hs = openhs;
            }
            self.swpoles.push(crate::geom::interp_point_offset(
                lead1, lead2, 1.0, hs as f64,
            ));
            self.swposts.push(crate::geom::interp_point_offset(
                point1, point2, 1.0, hs as f64,
            ));
        }
        self.swpoles.push(lead2);
        self.sw.pos_count = if self.has_center_off() { 3 } else { tc as i32 };
        self.alloc_nodes();
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        if self.sw.position == 2 && self.has_center_off() {
            return false;
        }
        (n1 == 0 && n2 == self.sw.position as usize + 1)
            || (n2 == 0 && n1 == self.sw.position as usize + 1)
    }

    fn connection_node_count(&self) -> usize {
        1 + self.throw_count as usize
    }

    fn voltage_source_count(&self) -> usize {
        if self.sw.position == 2 && self.has_center_off() {
            0
        } else {
            1
        }
    }

    fn stamp(&mut self, st: &mut State) {
        if self.sw.position == 2 && self.has_center_off() {
            return;
        }
        let n0 = self.sw.base.nodes[0];
        let n1 = self.sw.base.nodes[self.sw.position as usize + 1];
        st.stamp_voltage_source(n0, n1, self.sw.base.volt_source as usize, 0.0);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        if self.sw.position == 2 && self.has_center_off() {
            self.sw.base.current = 0.0;
        }
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 0 {
            return -self.sw.base.current;
        }
        if n == self.sw.position as usize + 1 {
            return self.sw.base.current;
        }
        0.0
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        const OPENHS: i32 = 16;
        let (point1, lead1) = (self.sw.base.point1, self.sw.base.lead1);
        self.set_bbox_pts(point1, self.sw.base.point2, OPENHS as f64);
        if let (Some(a), Some(b)) = (self.swposts.first(), self.swposts.last()) {
            self.adjust_bbox_pts(*a, *b);
        }
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.sw.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        for i in 0..self.throw_count as usize {
            let c = ctx.voltage_color(self.sw.base.volts[i + 1], hl);
            d.set_color(&c);
            draw_thick_line(d, self.swpoles[i], self.swposts[i]);
        }
        if !hl {
            let c = ctx.s.white_color.clone();
            d.set_color(&c);
        }
        if let Some(pole) = self.swpoles.get(self.sw.position as usize) {
            draw_thick_line(d, lead1, *pole);
        }
        let cur = self.sw.base.current;
        let b = &mut self.sw.base;
        b.curcount = crate::elm::dot_count_add(cur, b.curcount, ctx.s);
        let cc = self.sw.base.curcount;
        self.draw_dots_range(d, ctx, point1, lead1, cc);
        if self.sw.position != 2 {
            if let (Some(p), Some(s)) = (
                self.swpoles.get(self.sw.position as usize).copied(),
                self.swposts.get(self.sw.position as usize).copied(),
            ) {
                self.draw_dots_range(d, ctx, p, s, cc);
            }
        }
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        self.sw.edit_info(n)
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        self.sw.set_edit_value(n, ei, st);
    }

    /// Rotate through the throws. `Switch2Elm` keeps its state in an embedded
    /// `SwitchElm`, so the inherent `toggle` must be forwarded — and after a
    /// flip the throw count may change, which moves the poles.
    fn toggle(&mut self) {
        self.sw.pos_count = if self.has_center_off() {
            3
        } else {
            self.throw_count
        };
        self.sw.toggle();
        self.set_points();
    }

    fn momentary(&self) -> bool {
        self.sw.momentary
    }

    /// `getSwitchRect`: the lever sweeps to a *pole*, not along the axis, so the
    /// clickable area is the first lead plus the first and last pole — the band the
    /// lever travels through. With the SPST formula (lead1..lead2) the swung-to
    /// pole fell outside the rect, so clicking the lever where it actually is did
    /// nothing.
    fn switch_rect(&self) -> crate::geom::Rect {
        let lead1 = self.sw.base.lead1;
        let mut r = crate::geom::Rect::new(lead1.x, lead1.y, 0, 0);
        if let Some(first) = self.swpoles.first() {
            r = r.union(&crate::geom::Rect::new(first.x, first.y, 0, 0));
        }
        let last = (self.throw_count - 1).max(0) as usize;
        if let Some(p) = self.swpoles.get(last) {
            r = r.union(&crate::geom::Rect::new(p.x, p.y, 0, 0));
        }
        r
    }

    fn display_name(&self) -> String {
        "switch (SPDT)".to_string()
    }
}

/// `MBBSwitchElm` — a make-before-break switch (dump type 416).
///
/// One lever drives two poles through four positions: pole 1, both poles, pole
/// 2, both poles again. "Both" is not a third contact but the two poles
/// bridged, which is why the element owns **two** zero-volt sources — a closed
/// connection is a voltage source of 0 V, so bridging two poles to the common
/// node needs one source per pole.
///
/// The Java class extends `SwitchElm`, so the lever state (`position`,
/// `momentary`, `posCount`) lives in the embedded switch, exactly as
/// [`Switch2Elm`] does here.
///
/// `link` groups switches so that flipping one flips the rest. The original did
/// that by walking the element list from `toggle()`, which [`Elm::toggle`]
/// cannot reach (it only gets `&mut self`); a grouped switch therefore moves one
/// member per click in this port. [`Switch2Elm`] has the same restriction. The
/// field itself, its place in the save format and its edit row are ported.
///
/// `hasGroundConnection` is deliberately not overridden: the Java class does not
/// override it either, so both inherit `CircuitElm`'s default of `false`.
pub struct MbbSwitchElm {
    pub sw: SwitchElm,
    /// Switch group; 0 means the switch is on its own.
    pub link: i32,
    /// Global voltage-source numbers, assigned during analysis. Java leaves the
    /// slots at zero and `set_current` compares against them, so a slot that was
    /// never assigned still matches nothing.
    pub volt_sources: [i32; 2],
    /// One current per pole.
    pub currents: [f64; 2],
    /// One dot phase per pole plus one for the common lead.
    pub curcounts: [f64; 3],
    pub swposts: [Point; 2],
    pub swpoles: [Point; 2],
}

impl MbbSwitchElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = MbbSwitchElm {
            sw: SwitchElm::new_momentary(x, y, false),
            link: 0,
            volt_sources: [0; 2],
            currents: [0.0; 2],
            curcounts: [0.0; 3],
            swposts: [Point::new(0, 0); 2],
            swpoles: [Point::new(0, 0); 2],
        };
        e.sw.base.no_diagonal = true;
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let mut e = MbbSwitchElm {
            sw: SwitchElm::undump(x1, y1, x2, y2, f, toks)?,
            link: toks.next_i32()?,
            volt_sources: [0; 2],
            currents: [0.0; 2],
            curcounts: [0.0; 3],
            swposts: [Point::new(0, 0); 2],
            swpoles: [Point::new(0, 0); 2],
        };
        e.sw.base.no_diagonal = true;
        Some(e)
    }

    /// Are the two poles bridged (positions 1 and 3)?
    ///
    /// Java cached this in a field that `getVoltageSourceCount` set as a side
    /// effect, so until the next `analyzeCircuit` everything else saw a stale
    /// value. It is a pure function of the position, so the port derives it.
    fn both(&self) -> bool {
        self.sw.position == 1 || self.sw.position == 3
    }

    /// The slot the first of the element's voltage sources drives: both poles'
    /// shared contact when they are bridged, otherwise the selected pole.
    fn pole(&self) -> usize {
        if self.both() {
            0
        } else {
            (self.sw.position / 2) as usize
        }
    }

    fn info_name(&self) -> String {
        format!(
            "switch ({}, MBB)",
            if self.link == 0 { "SPDT" } else { "DPDT" }
        )
    }
}

impl Elm for MbbSwitchElm {
    fn base(&self) -> &crate::elm::Base {
        &self.sw.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.sw.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::MbbSwitch
    }
    fn dump_type(&self) -> i32 {
        416
    }

    fn dump(&self) -> String {
        // `super.dump()` reached `SwitchElm.dump`, whose `super.dump()` in turn
        // dispatched on the overridden getDumpType — hence 416 followed by the
        // switch fields and then the group.
        format!(
            "{} {} {} {}",
            self.dump_base(),
            self.sw.position,
            if self.sw.momentary { "true" } else { "false" },
            self.link
        )
    }

    fn post_count(&self) -> usize {
        3
    }

    fn post(&self, n: usize) -> Point {
        if n == 0 {
            self.sw.base.point1
        } else {
            self.swposts
                .get(n - 1)
                .copied()
                .unwrap_or(self.sw.base.point2)
        }
    }

    fn set_points(&mut self) {
        // `SwitchElm.setPoints` already runs `calcLeads(32)`; the original ran
        // it a second time, which only recomputes the same two points.
        self.sw.set_points();
        let (point1, point2) = (self.sw.base.point1, self.sw.base.point2);
        let (lead1, lead2) = (self.sw.base.lead1, self.sw.base.lead2);
        for i in 0..2i32 {
            // `hs = -openhs * (i - (2 - 1) / 2)`, then pole 0 lifted to
            // +openhs: Java's integer division makes the offset zero, so the
            // two poles straddle the axis at +openhs and -openhs.
            let hs = if i == 0 { OPENHS } else { -OPENHS };
            self.swpoles[i as usize] =
                crate::geom::interp_point_offset(lead1, lead2, 1.0, hs as f64);
            self.swposts[i as usize] =
                crate::geom::interp_point_offset(point1, point2, 1.0, hs as f64);
        }
        // Four positions: pole 1, both, pole 2, both.
        self.sw.pos_count = 4;
        self.alloc_nodes();
    }

    fn connection(&self, n1: usize, n2: usize) -> bool {
        if self.both() {
            return true;
        }
        // `comparePair(n1, n2, 0, 1 + position/2)`.
        let pole = 1 + self.pole();
        (n1 == 0 && n2 == pole) || (n2 == 0 && n1 == pole)
    }

    fn is_wire(&self) -> bool {
        true
    }

    /// Two sources in the "both" positions, one otherwise.
    fn voltage_source_count(&self) -> usize {
        if self.both() {
            2
        } else {
            1
        }
    }

    fn set_voltage_source(&mut self, n: usize, v: i32) {
        if n < self.volt_sources.len() {
            self.volt_sources[n] = v;
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let (n0, n1, n2) = (
            self.sw.base.nodes[0],
            self.sw.base.nodes[1],
            self.sw.base.nodes[2],
        );
        let mut vs = 0usize;
        if self.both() || self.sw.position == 0 {
            st.stamp_voltage_source(n0, n1, self.volt_sources[vs] as usize, 0.0);
            vs += 1;
        }
        if self.both() || self.sw.position == 2 {
            st.stamp_voltage_source(n0, n2, self.volt_sources[vs] as usize, 0.0);
        }
    }

    /// `setCurrent(vn, c)`: the solver hands over the *global* source number of
    /// each source this element owns.
    fn set_current(&mut self, vn: i32, c: f64) {
        if vn == self.volt_sources[0] {
            self.currents[self.pole()] = c;
        } else if vn == self.volt_sources[1] {
            self.currents[1] = c;
        }
    }

    fn calculate_current(&mut self, _st: &mut State) {
        // Make sure the current of an unconnected pole is zero.
        if !self.both() {
            self.currents[1 - self.pole()] = 0.0;
        }
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 0 {
            return -self.currents[0] - self.currents[1];
        }
        self.currents.get(n - 1).copied().unwrap_or(0.0)
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = self.info_name();
        arr[1] = format!("I = {}", units::get_current_dtext(self.get_current()));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, lead1) = (self.sw.base.point1, self.sw.base.lead1);
        self.set_bbox_pts(point1, self.sw.base.point2, OPENHS as f64);
        self.adjust_bbox_pts(self.swposts[0], self.swposts[1]);

        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.sw.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);

        for i in 0..2 {
            let c = ctx.voltage_color(self.sw.base.volts[i + 1], hl);
            d.set_color(&c);
            draw_thick_line(d, self.swpoles[i], self.swposts[i]);
        }

        if !hl {
            let c = ctx.s.white_color.clone();
            d.set_color(&c);
        }
        // The lever arm: both poles in the "both" positions, otherwise one.
        if self.both() || self.sw.position == 0 {
            draw_thick_line(d, lead1, self.swpoles[0]);
        }
        if self.both() || self.sw.position == 2 {
            draw_thick_line(d, lead1, self.swpoles[1]);
        }

        for i in 0..2 {
            self.curcounts[i] =
                crate::elm::dot_count_add(self.currents[i], self.curcounts[i], ctx.s);
            let cc = self.curcounts[i];
            self.draw_dots_range(d, ctx, self.swpoles[i], self.swposts[i], cc);
        }
        self.curcounts[2] = crate::elm::dot_count_add(
            self.currents[0] + self.currents[1],
            self.curcounts[2],
            ctx.s,
        );
        let cc = self.curcounts[2];
        self.draw_dots_range(d, ctx, point1, lead1, cc);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n == 1 {
            let mut ei = crate::elm::EditInfo::text("Switch Group", self.link as f64);
            ei.dimensionless = true;
            return Some(ei);
        }
        self.sw.edit_info(n)
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        if n == 1 {
            self.link = ei.value as i32;
            return;
        }
        self.sw.set_edit_value(n, ei, st);
    }

    /// Java returns 0, i.e. no keyboard shortcut.
    fn shortcut(&self) -> char {
        '\0'
    }

    fn toggle(&mut self) {
        self.sw.pos_count = 4;
        self.sw.toggle();
    }

    fn momentary(&self) -> bool {
        self.sw.momentary
    }

    /// `getSwitchRect`: the lever sweeps to either pole, so the clickable area
    /// is the first lead plus both poles — the same union of zero-sized
    /// rectangles `SwitchElm` builds.
    fn switch_rect(&self) -> crate::geom::Rect {
        let lead1 = self.sw.base.lead1;
        let mut r = crate::geom::Rect::new(lead1.x, lead1.y, 0, 0);
        for p in self.swpoles {
            r = r.union(&crate::geom::Rect::new(p.x, p.y, 0, 0));
        }
        r
    }

    fn display_name(&self) -> String {
        self.info_name()
    }
}

/// `LogicInputElm`.
pub struct LogicInputElm {
    pub sw: SwitchElm,
    pub hi_v: f64,
    pub lo_v: f64,
}

const LI_FLAG_TERNARY: i32 = 1;
const LI_FLAG_NUMERIC: i32 = 2;

impl LogicInputElm {
    pub fn new(x: i32, y: i32) -> Self {
        LogicInputElm {
            sw: SwitchElm::new_momentary(x, y, false),
            hi_v: 5.0,
            lo_v: 0.0,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let mut position = 0;
        let mut momentary = false;
        if !undump_switch_state(toks, true, &mut momentary, &mut position) {
            return None;
        }
        let hi_v = toks.next_f64().unwrap_or(5.0);
        let lo_v = toks.next_f64().unwrap_or(0.0);
        let mut e = LogicInputElm {
            sw: SwitchElm {
                base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
                momentary,
                position,
                pos_count: 2,
            },
            hi_v,
            lo_v,
        };
        if e.is_ternary() {
            e.sw.pos_count = 3;
        }
        Some(e)
    }

    pub fn is_ternary(&self) -> bool {
        self.sw.base.flags & LI_FLAG_TERNARY != 0
    }

    pub fn is_numeric(&self) -> bool {
        self.sw.base.flags & (LI_FLAG_TERNARY | LI_FLAG_NUMERIC) != 0
    }
}

impl Elm for LogicInputElm {
    fn base(&self) -> &crate::elm::Base {
        &self.sw.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.sw.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::LogicInput
    }
    fn dump_type(&self) -> i32 {
        'L' as i32
    }

    fn dump(&self) -> String {
        // As with Switch2Elm, `super.dump()` dispatched on the overridden
        // getDumpType, so the SwitchElm fields are written under 'L'.
        let b = &self.sw.base;
        format!(
            "L {} {} {} {} {} {} {} {} {}",
            b.x,
            b.y,
            b.x2,
            b.y2,
            b.flags,
            self.sw.position,
            if self.sw.momentary { "true" } else { "false" },
            self.hi_v,
            self.lo_v
        )
    }

    fn post_count(&self) -> usize {
        1
    }

    fn set_points(&mut self) {
        self.sw.base_set_points();
        let dn = self.sw.base.dn;
        self.sw.base.lead1 =
            interp_point(self.sw.base.point1, self.sw.base.point2, 1.0 - 12.0 / dn);
    }

    fn has_ground_connection(&self, _n1: usize) -> bool {
        true
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn stamp(&mut self, st: &mut State) {
        let mut v = if self.sw.position == 0 {
            self.lo_v
        } else {
            self.hi_v
        };
        if self.is_ternary() {
            v = self.sw.position as f64 * 2.5;
        }
        let n0 = self.sw.base.nodes[0];
        st.stamp_voltage_source(0, n0, self.sw.base.volt_source as usize, v);
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        self.sw.base.current
    }

    fn get_voltage_diff(&self) -> f64 {
        self.sw.base.volts[0]
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "logic input".to_string();
        let mut s = if self.sw.position == 0 {
            "low".to_string()
        } else {
            "high".to_string()
        };
        if self.is_numeric() {
            s = format!("{}", self.sw.position);
        }
        arr[1] = format!("{s} ({})", units::get_voltage_text(self.sw.base.volts[0]));
        arr[2] = format!("I = {}", units::get_current_text(self.sw.base.current));
    }

    /// The input's driven voltage and its switch position.
    fn measurement(&self) -> Option<crate::elm::Measurement> {
        Some(crate::elm::Measurement::new(
            "logic input",
            "LogicInput",
            vec![
                crate::elm::MeasurementRow::new("Value", self.sw.base.volts[0], "V"),
                crate::elm::MeasurementRow::new("Position", self.sw.position as f64, ""),
            ],
        ))
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = self.needs_highlight(ctx);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.white_color.clone()
        };
        let s = if self.sw.position == 0 {
            "L".to_string()
        } else {
            "H".to_string()
        };
        let s = if self.is_numeric() {
            format!("{}", self.sw.position)
        } else {
            s
        };
        let (point1, lead1) = (self.sw.base.point1, self.sw.base.lead1);
        self.set_bbox_pts(point1, lead1, 0.0);
        d.set_color(&col);
        d.set_font(20.0, true);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string(&s, self.sw.base.x2, self.sw.base.y2);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        let c = ctx.voltage_color(self.sw.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        let cur = self.sw.base.current;
        let b = &mut self.sw.base;
        b.curcount = crate::elm::dot_count_add(-cur, b.curcount, ctx.s);
        let cc = self.sw.base.curcount;
        self.draw_dots_range(d, ctx, point1, lead1, -cc);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::checkbox(
                "Momentary Switch",
                0.0,
                self.sw.momentary,
            )),
            1 => Some(crate::elm::EditInfo::text("High Voltage", self.hi_v)),
            2 => Some(crate::elm::EditInfo::text("Low Voltage", self.lo_v)),
            3 => Some(crate::elm::EditInfo::checkbox(
                "Numeric",
                0.0,
                self.is_numeric(),
            )),
            4 => Some(crate::elm::EditInfo::checkbox(
                "Ternary",
                0.0,
                self.is_ternary(),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            self.sw.momentary = ei.checked();
        }
        if n == 1 {
            self.hi_v = ei.value;
        }
        if n == 2 {
            self.lo_v = ei.value;
        }
        if n == 3 {
            if ei.checked() {
                self.sw.base.flags |= LI_FLAG_NUMERIC;
            } else {
                self.sw.base.flags &= !LI_FLAG_NUMERIC;
            }
        }
        if n == 4 {
            if ei.checked() {
                self.sw.base.flags |= LI_FLAG_TERNARY;
            } else {
                self.sw.base.flags &= !LI_FLAG_TERNARY;
            }
            self.sw.pos_count = if self.is_ternary() { 3 } else { 2 };
        }
    }

    fn shortcut(&self) -> char {
        'i'
    }

    /// Cycle through the logic levels. This is a `SwitchElm` subclass, so the
    /// GUI's click-to-flip path must reach the embedded switch.
    fn toggle(&mut self) {
        self.sw.pos_count = if self.is_ternary() { 3 } else { 2 };
        self.sw.toggle();
    }

    fn momentary(&self) -> bool {
        self.sw.momentary
    }

    /// `getSwitchRect`: a 20x20 box around the lever, which this element draws at
    /// its second point (the "L"/"H"/digit label). The SPST formula covered the
    /// axis instead, so clicking the digit did nothing.
    fn switch_rect(&self) -> crate::geom::Rect {
        let b = &self.sw.base;
        crate::geom::Rect::new(b.x2 - 10, b.y2 - 10, 20, 20)
    }

    fn display_name(&self) -> String {
        "logic input".to_string()
    }
}

/// `LogicOutputElm`.
pub struct LogicOutputElm {
    pub base: crate::elm::Base,
    pub threshold: f64,
    pub value: String,
}

const LO_FLAG_TERNARY: i32 = 1;
const LO_FLAG_NUMERIC: i32 = 2;
const LO_FLAG_PULLDOWN: i32 = 4;

impl LogicOutputElm {
    pub fn new(x: i32, y: i32) -> Self {
        LogicOutputElm {
            base: crate::elm::Base::at(x, y),
            threshold: 2.5,
            value: String::new(),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        LogicOutputElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            threshold: toks.next_f64().unwrap_or(2.5),
            value: String::new(),
        }
    }

    pub fn is_ternary(&self) -> bool {
        self.base.flags & LO_FLAG_TERNARY != 0
    }
    pub fn is_numeric(&self) -> bool {
        self.base.flags & (LO_FLAG_TERNARY | LO_FLAG_NUMERIC) != 0
    }
    pub fn needs_pull_down(&self) -> bool {
        self.base.flags & LO_FLAG_PULLDOWN != 0
    }
}

impl Elm for LogicOutputElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::LogicOutput
    }
    fn dump_type(&self) -> i32 {
        'M' as i32
    }

    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.threshold)
    }

    fn post_count(&self) -> usize {
        1
    }

    fn set_points(&mut self) {
        self.base_set_points();
        let dn = self.base.dn;
        self.base.lead1 = interp_point(self.base.point1, self.base.point2, 1.0 - 12.0 / dn);
    }

    fn stamp(&mut self, st: &mut State) {
        if self.needs_pull_down() {
            let n0 = self.base.nodes[0];
            st.stamp_resistor(n0, 0, 1e6);
        }
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    /// The output's node voltage, next to the threshold it is compared with so
    /// a panel can show which side of it the element is on.
    ///
    /// The element's own `value` string is not read: `draw` is the only thing
    /// that writes it, so it is stale whenever no frame has been painted.
    fn measurement(&self) -> Option<crate::elm::Measurement> {
        Some(crate::elm::Measurement::new(
            "logic output",
            "LogicOutput",
            vec![
                crate::elm::MeasurementRow::new("Value", self.base.volts[0], "V"),
                crate::elm::MeasurementRow::new("Threshold", self.threshold, "V"),
            ],
        ))
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "logic output".to_string();
        arr[1] = if self.base.volts[0] < self.threshold {
            "low".to_string()
        } else {
            "high".to_string()
        };
        if self.is_numeric() {
            arr[1] = self.value.clone();
        }
        arr[2] = format!("V = {}", units::get_voltage_text(self.base.volts[0]));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let v = self.base.volts[0];
        let mut s = if v < self.threshold { "L" } else { "H" }.to_string();
        if self.is_ternary() {
            s = if v > 3.75 {
                "2"
            } else if v > 1.25 {
                "1"
            } else {
                "0"
            }
            .to_string();
        } else if self.is_numeric() {
            s = if v < self.threshold { "0" } else { "1" }.to_string();
        }
        self.value = s.clone();
        let (point1, lead1) = (self.base.point1, self.base.lead1);
        self.set_bbox_pts(point1, lead1, 0.0);
        let gray = ctx.s.light_gray_color.clone();
        d.set_color(&gray);
        d.set_font(20.0, true);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string(&s, self.base.x2, self.base.y2);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(v, hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::text("Threshold", self.threshold)),
            1 => Some(crate::elm::EditInfo::checkbox(
                "Current Required",
                0.0,
                self.needs_pull_down(),
            )),
            2 => Some(crate::elm::EditInfo::checkbox(
                "Numeric",
                0.0,
                self.is_numeric(),
            )),
            3 => Some(crate::elm::EditInfo::checkbox(
                "Ternary",
                0.0,
                self.is_ternary(),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            self.threshold = ei.value;
        }
        if n == 1 {
            if ei.checked() {
                self.base.flags = LO_FLAG_PULLDOWN;
            } else {
                self.base.flags &= !LO_FLAG_PULLDOWN;
            }
        }
        if n == 2 {
            if ei.checked() {
                self.base.flags |= LO_FLAG_NUMERIC;
            } else {
                self.base.flags &= !LO_FLAG_NUMERIC;
            }
        }
        if n == 3 {
            if ei.checked() {
                self.base.flags |= LO_FLAG_TERNARY;
            } else {
                self.base.flags &= !LO_FLAG_TERNARY;
            }
        }
    }

    fn shortcut(&self) -> char {
        'o'
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Editor;
    use crate::elm::{is_a, EditWidget, ElmKind};
    use crate::parse::{dump_circuit, read_circuit};
    use crate::sim::Simulator;

    const OPTS: &str = "$ 1 0.000005 10.20027730826997 50 5 50 0.00000000005";

    /// Parse `body`, dump it, parse and dump again; return the stable text.
    ///
    /// The first dump also proves the registry actually built the element: an
    /// unported dump type is skipped silently, which would leave no element line
    /// at all.
    fn one_line(body: &str) -> String {
        let text = format!("{OPTS}\n{body}\n");
        let mut sim = Simulator::new();
        read_circuit(&mut sim, &text, 0);
        assert_eq!(
            sim.elms.len(),
            1,
            "not exactly one element built from {body}"
        );
        let d1 = dump_circuit(&sim);
        let mut sim2 = Simulator::new();
        read_circuit(&mut sim2, &d1, 0);
        let d2 = dump_circuit(&sim2);
        assert_eq!(d1, d2, "dump not idempotent for {body}");
        d1.lines().nth(1).unwrap().to_string()
    }

    /// Build a 416 element from its own dump line, ready to be inspected.
    fn parse(line: &str) -> MbbSwitchElm {
        let mut toks = Tokens::new(line);
        assert_eq!(toks.next().as_deref(), Some("416"), "not a 416 line");
        let x1 = toks.next_i32().unwrap();
        let y1 = toks.next_i32().unwrap();
        let x2 = toks.next_i32().unwrap();
        let y2 = toks.next_i32().unwrap();
        let f = toks.next_i32().unwrap();
        let mut e = MbbSwitchElm::undump(x1, y1, x2, y2, f, &mut toks).expect("416 line parses");
        e.set_points();
        e.alloc_nodes();
        e
    }

    /// An SPDT switch with the geometry of `3way.txt`'s first one: common at
    /// (112,208), throws at (192,192) and (192,224).
    fn spdt(x1: i32, y1: i32, x2: i32, y2: i32) -> Switch2Elm {
        let mut e = Switch2Elm::new(x1, y1);
        e.sw.base.x2 = x2;
        e.sw.base.y2 = y2;
        e.set_points();
        e.alloc_nodes();
        e
    }

    /// The SPDT lever swings *to a pole*, so the clickable area has to reach where
    /// the lever ends up, not just span the axis between its leads.
    #[test]
    fn spdt_switch_rect_reaches_the_pole_the_lever_swings_to() {
        // `calcLeads(32)` puts the leads 24 units in from each post, so lead1 is
        // (136,208) and lead2 (168,208). The poles sit at lead2 ± openhs, i.e.
        // (168,192) and (168,224) — the integer division in the original's
        // `-openhs*(i-(throwCount-1)/2)` makes the offset a full 16 both ways.
        let e = spdt(112, 208, 192, 208);
        let r = e.switch_rect();
        assert_eq!(
            (r.x, r.y, r.width, r.height),
            (136, 192, 32, 32),
            "rect bounds"
        );
        assert!(r.contains(137, 208), "lead1 is not clickable: {r:?}");
        assert!(
            r.contains(167, 193),
            "lever swung up is not clickable: {r:?}"
        );
        assert!(
            r.contains(167, 223),
            "lever swung down is not clickable — the SPST rectangle stopped at y=208: {r:?}"
        );
        assert!(
            r.contains(137, 210),
            "the band between the two poles is not clickable: {r:?}"
        );
    }

    /// The same thing through the path the GUI takes: a press where the lever is
    /// toggles, and it does so again after the lever has moved.
    #[test]
    fn clicking_the_spdt_where_the_lever_is_toggles_it() {
        let mut sim = Simulator::new();
        sim.add_elm(Box::new(spdt(112, 208, 192, 208)));
        assert!(
            dump_circuit(&sim).contains("S 112 208 192 208 0 0 false"),
            "position starts at 0: {}",
            dump_circuit(&sim)
        );

        // Position 0: the lever points at the upper pole, near (168,192).
        assert_eq!(Editor::switch_at(&sim, 166, 194), Some(0), "upper pole");
        assert!(Editor::toggle_switch(&mut sim, 0));
        assert!(
            dump_circuit(&sim).contains("S 112 208 192 208 0 1 false"),
            "the flip did not reach the dump: {}",
            dump_circuit(&sim)
        );

        // Now the lever is at the lower pole. With the SPST rectangle this click
        // found nothing at all and the switch looked stuck.
        assert_eq!(Editor::switch_at(&sim, 166, 222), Some(0), "lower pole");
        assert!(Editor::toggle_switch(&mut sim, 0));
        assert!(dump_circuit(&sim).contains("S 112 208 192 208 0 0 false"));
    }

    /// The logic input's lever is the digit it draws at its second point, so that
    /// is what has to be clickable (`LogicInputElm.getSwitchRect`).
    #[test]
    fn logic_input_switch_rect_is_the_digit_box() {
        let mut e = LogicInputElm::new(0, 0);
        e.base_mut().x2 = 64;
        e.base_mut().y2 = 0;
        e.set_points();
        e.alloc_nodes();
        let r = e.switch_rect();
        assert_eq!(
            (r.x, r.y, r.width, r.height),
            (54, -10, 20, 20),
            "digit box"
        );
        assert!(
            r.contains(64, 0),
            "the digit itself is not clickable: {r:?}"
        );
        assert!(
            !r.contains(0, 0),
            "the wire end should not toggle it: {r:?}"
        );
    }

    #[test]
    fn mbb_is_registered_as_a_switch() {
        use crate::elm::registry;
        assert!(registry::is_ported(416));
        assert_eq!(registry::kind_for_type(416), Some(ElmKind::MbbSwitch));
        assert!(is_a(ElmKind::MbbSwitch, ElmKind::Switch));
        assert!(registry::construct_element("MBBSwitchElm", 0, 0).is_some());
    }

    #[test]
    fn the_push_switch_menu_entry_builds_an_open_momentary_switch() {
        // `PushSwitchElm` is a menu class only: `SwitchElm(xx, yy, true)`,
        // saved through `getDumpClass()` as a plain `s` line.
        use crate::elm::registry;
        let mut e = registry::construct_element("PushSwitchElm", 0, 0).expect("constructible");
        assert!(is_a(e.kind(), ElmKind::Switch));
        assert!(e.momentary());
        e.base_mut().x2 = 64;
        e.set_points();
        assert_eq!(e.dump(), "s 0 0 64 0 0 1 true", "open until pressed");
    }

    #[test]
    fn mbb_dump_round_trip_keeps_position_and_link() {
        // `super.dump()` in the original reached SwitchElm's, which reached
        // CircuitElm's overridden getDumpType — so the line is 416, the switch
        // fields, then the group.
        assert_eq!(
            one_line("416 0 0 64 0 0 2 false 7"),
            "416 0 0 64 0 0 2 false 7"
        );
        assert_eq!(
            one_line("416 0 0 64 0 0 1 true 0"),
            "416 0 0 64 0 0 1 true 0"
        );
    }

    #[test]
    fn mbb_has_four_positions_and_cycles_through_them() {
        let mut e = parse("416 0 0 64 0 0 0 false 0");
        assert_eq!(e.sw.pos_count, 4);
        assert_eq!(e.sw.position, 0);
        let mut seen = Vec::new();
        for _ in 0..4 {
            e.toggle();
            seen.push(e.sw.position);
        }
        assert_eq!(seen, vec![1, 2, 3, 0], "pole 1, both, pole 2, both");
    }

    #[test]
    fn mbb_connection_pattern_for_all_four_positions() {
        // `both` is positions 1 and 3; otherwise only the pole at
        // `1 + position/2` is joined to the common post.
        for (position, pole1, pole2) in [
            (0, true, false),
            (1, true, true),
            (2, false, true),
            (3, true, true),
        ] {
            let mut e = parse(&format!("416 0 0 64 0 0 {position} false 0"));
            e.set_points();
            assert_eq!(e.connection(0, 1), pole1, "position {position}, pole 1");
            assert_eq!(e.connection(1, 0), pole1, "position {position}, reversed");
            assert_eq!(e.connection(0, 2), pole2, "position {position}, pole 2");
            assert_eq!(
                e.connection(1, 2),
                pole1 && pole2,
                "position {position}: the two poles are only joined in the both positions"
            );
            assert!(
                e.is_wire(),
                "position {position}: a closed contact is a wire"
            );
            assert_eq!(
                e.voltage_source_count(),
                if pole1 && pole2 { 2 } else { 1 },
                "position {position}: one zero-volt source per closed contact"
            );
        }
    }

    #[test]
    fn mbb_geometry_puts_the_poles_across_the_axis() {
        let mut e = parse("416 0 0 64 0 0 0 false 3");
        e.set_points();
        assert_eq!(e.post_count(), 3);
        assert_eq!(e.post(0), Point::new(0, 0), "the common post");
        assert_eq!(e.post(1), Point::new(64, -16), "pole 1 sits above the axis");
        assert_eq!(e.post(2), Point::new(64, 16), "pole 2 sits below it");
        // The lever reaches the selected pole, and the click target covers both
        // of them plus the first lead (`getSwitchRect`).
        let r = e.switch_rect();
        // `Rect::union` of the first lead and the two poles; the poles sit on
        // the rectangle's right edge, which `contains` excludes (as Java's
        // Rectangle does), so probe just inside it.
        assert!(r.contains(47, -15), "pole 1 inside {r:?}");
        assert!(r.contains(47, 15), "pole 2 inside {r:?}");
        assert!(r.contains(16, 0), "first lead inside {r:?}");
    }

    #[test]
    fn mbb_currents_follow_the_connected_pole() {
        let mut e = parse("416 0 0 64 0 0 0 false 0");
        e.set_points();
        // Analysis hands out the global voltage-source numbers.
        e.set_voltage_source(0, 4);
        e.set_voltage_source(1, 5);
        e.set_voltage_source(2, 6);
        assert_eq!(e.volt_sources, [4, 5], "there is no third source slot");

        let mut st = State::default();
        // Position 0 owns one source, and it belongs to pole 1.
        e.set_current(4, 2.0);
        e.calculate_current(&mut st);
        assert_eq!(e.currents, [2.0, 0.0]);
        assert_eq!(e.get_current_into_node(0), -2.0, "the common post");
        assert_eq!(e.get_current_into_node(1), 2.0);
        assert_eq!(e.get_current_into_node(2), 0.0, "pole 2 is disconnected");

        // Position 2 owns one source too, but it belongs to pole 2 — and the
        // unconnected pole is now the first one.
        e.sw.position = 2;
        e.set_current(4, 3.0);
        e.calculate_current(&mut st);
        assert_eq!(e.currents, [0.0, 3.0]);

        // Position 1 has two sources, one per pole.
        e.sw.position = 1;
        e.set_current(4, 1.0);
        e.set_current(5, 2.0);
        e.calculate_current(&mut st);
        assert_eq!(e.currents, [1.0, 2.0]);
        assert_eq!(e.get_current_into_node(0), -3.0);
        assert_eq!(e.get_current_into_node(1), 1.0);
        assert_eq!(e.get_current_into_node(2), 2.0);
    }

    #[test]
    fn mbb_edit_rows_are_the_checkbox_and_the_group() {
        let mut e = parse("416 0 0 64 0 0 1 false 5");
        let momentary = e.edit_info(0).expect("the momentary row");
        assert_eq!(momentary.widget, EditWidget::Checkbox(false));
        let group = e.edit_info(1).expect("the switch group row");
        assert_eq!(group.name, "Switch Group");
        assert_eq!(group.value, 5.0);
        assert!(group.dimensionless, "a group number has no unit");
        assert!(e.edit_info(2).is_none());

        let mut st = State::default();
        let mut ei = group.clone();
        ei.value = 12.0;
        e.set_edit_value(1, &ei, &mut st);
        assert_eq!(e.link, 12);
        // Row 0 still reaches the embedded switch.
        let mut ei = momentary.clone();
        ei.widget = EditWidget::Checkbox(true);
        e.set_edit_value(0, &ei, &mut st);
        assert!(e.sw.momentary);
        assert!(e.momentary());
        assert_eq!(
            e.sw.position, 1,
            "editing the checkbox does not move the lever"
        );
    }
}

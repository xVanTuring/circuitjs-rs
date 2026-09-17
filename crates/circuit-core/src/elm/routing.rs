// SPDX-License-Identifier: GPL-2.0-or-later
//! Wires, ground, labelled nodes, and graphic elements — a port of
//! CircuitJS1's `WireElm`, `GroundElm`, `LabeledNodeElm`, `TextElm` and
//! `BoxElm` (Copyright (C) Paul Falstad and Iain Sharp).

use std::cell::Cell;
use std::collections::HashMap;

use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{draw_thick_line, Elm, ElmKind, NodeRef};
use crate::geom::{interp_point, interp_point2, isign, Point};
use crate::parse::Tokens;
use crate::sim::State;
use crate::units;

/// `WireElm`.
pub struct WireElm {
    pub base: crate::elm::Base,
    pub has_wire_info: bool,
}

const WIRE_FLAG_SHOWCURRENT: i32 = 1;
const WIRE_FLAG_SHOWVOLTAGE: i32 = 2;

impl WireElm {
    pub fn new(x: i32, y: i32) -> Self {
        WireElm {
            base: crate::elm::Base::at(x, y),
            has_wire_info: false,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Self {
        WireElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            has_wire_info: false,
        }
    }

    pub fn must_show_current(&self) -> bool {
        self.base.flags & WIRE_FLAG_SHOWCURRENT != 0
    }

    pub fn must_show_voltage(&self) -> bool {
        self.base.flags & WIRE_FLAG_SHOWVOLTAGE != 0
    }

    /// `WireElm.hasWireInfo` — the scratch flag of the wire-current pass.
    pub fn has_wire_info(&self) -> bool {
        self.has_wire_info
    }

    pub fn set_has_wire_info(&mut self, v: bool) {
        self.has_wire_info = v;
    }
}

impl Elm for WireElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Wire
    }
    fn dump_type(&self) -> i32 {
        'w' as i32
    }

    fn is_wire(&self) -> bool {
        true
    }

    fn wire_info_gathered(&self) -> bool {
        self.has_wire_info
    }

    fn set_wire_info_gathered(&mut self, v: bool) {
        self.has_wire_info = v;
    }

    fn get_power(&self) -> f64 {
        0.0
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "wire".to_string();
        arr[1] = format!("I = {}", units::get_current_text(self.get_current()));
        arr[2] = format!("V = {}", units::get_voltage_text(self.base.volts[0]));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (p1, p2) = (self.base.point1, self.base.point2);
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, p1, p2);
        self.do_dots(d, ctx);
        self.set_bbox_pts(p1, p2, 3.0);
        let mut s = String::new();
        if self.must_show_current() {
            s = units::get_short_unit_text(self.get_current().abs(), "A");
        }
        if self.must_show_voltage() {
            if !s.is_empty() {
                s.push(' ');
            }
            s += &units::get_short_unit_text(self.base.volts[0], "V");
        }
        self.draw_values(d, ctx, &s, 4.0);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => Some(crate::elm::EditInfo::checkbox(
                "Show Current",
                0.0,
                self.must_show_current(),
            )),
            1 => Some(crate::elm::EditInfo::checkbox(
                "Show Voltage",
                0.0,
                self.must_show_voltage(),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            if ei.checked() {
                self.base.flags |= WIRE_FLAG_SHOWCURRENT;
            } else {
                self.base.flags &= !WIRE_FLAG_SHOWCURRENT;
            }
        }
        if n == 1 {
            if ei.checked() {
                self.base.flags |= WIRE_FLAG_SHOWVOLTAGE;
            } else {
                self.base.flags &= !WIRE_FLAG_SHOWVOLTAGE;
            }
        }
    }

    fn shortcut(&self) -> char {
        'w'
    }
}

/// `GroundElm`.
pub struct GroundElm {
    pub base: crate::elm::Base,
    pub symbol_type: i32,
}

/// The original remembered the last chosen symbol in a static.
pub static LAST_GROUND_SYMBOL: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(0);

impl GroundElm {
    pub fn new(x: i32, y: i32) -> Self {
        GroundElm {
            base: crate::elm::Base::at(x, y),
            symbol_type: LAST_GROUND_SYMBOL.load(std::sync::atomic::Ordering::Relaxed),
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Self {
        let mut symbol_type = 0;
        if let Some(t) = toks.next() {
            if let Ok(v) = t.parse::<i32>() {
                symbol_type = v;
            }
        }
        GroundElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            symbol_type,
        }
    }
}

impl Elm for GroundElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Ground
    }
    fn dump_type(&self) -> i32 {
        'g' as i32
    }

    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.symbol_type)
    }

    fn post_count(&self) -> usize {
        1
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn has_ground_connection(&self, _n1: usize) -> bool {
        true
    }

    fn set_current(&mut self, _vn: i32, c: f64) {
        self.base.current = -c;
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        -self.base.current
    }

    fn get_voltage_diff(&self) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        let n0 = self.base.nodes[0];
        st.stamp_voltage_source(0, n0, self.base.volt_source as usize, 0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "ground".to_string();
        arr[1] = format!("I = {}", units::get_current_text(self.get_current()));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (point1, point2, dn, dx, dy, dpx1, dpy1) = {
            let b = &self.base;
            (b.point1, b.point2, b.dn, b.dx, b.dy, b.dpx1, b.dpy1)
        };
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(0.0, hl);
        d.set_color(&c);
        draw_thick_line(d, point1, point2);
        match self.symbol_type {
            0 => {
                for i in 0..3 {
                    let a = 10 - i * 4;
                    let b = i * 5;
                    let (p1, p2) = interp_point2(point1, point2, 1.0 + b as f64 / dn, a as f64);
                    draw_thick_line(d, p1, p2);
                }
            }
            1 => {
                let (ps1, ps2) = interp_point2(point1, point2, 1.0, 10.0);
                draw_thick_line(d, ps1, ps2);
                for i in 0..=2 {
                    let p = interp_point(ps1, ps2, i as f64 / 2.0);
                    let ex = p.x as f64 - 5.0 * dpx1 + 8.0 * dx as f64 / dn;
                    let ey = p.y as f64 + 8.0 * dy as f64 / dn - 5.0 * dpy1;
                    draw_thick_line(d, p, Point::new(ex as i32, ey as i32));
                }
            }
            2 => {
                let (ps1, ps2) = interp_point2(point1, point2, 1.0, 10.0);
                draw_thick_line(d, ps1, ps2);
                let ps3x = (point2.x as f64 + 10.0 * dx as f64 / dn) as i32;
                let ps3y = (point2.y as f64 + 10.0 * dy as f64 / dn) as i32;
                draw_thick_line(d, ps1, Point::new(ps3x, ps3y));
                draw_thick_line(d, ps2, Point::new(ps3x, ps3y));
            }
            _ => {
                let (ps1, ps2) = interp_point2(point1, point2, 1.0, 10.0);
                draw_thick_line(d, ps1, ps2);
            }
        }
        let ps2 = interp_point(point1, point2, 1.0 + 11.0 / dn);
        self.do_dots(d, ctx);
        self.set_bbox_pts(point1, ps2, 11.0);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        if n != 0 {
            return None;
        }
        Some(crate::elm::EditInfo::choice(
            "Symbol",
            vec![
                "Earth".into(),
                "Chassis".into(),
                "Signal".into(),
                "Common".into(),
            ],
            self.symbol_type,
        ))
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            self.symbol_type = ei.selected();
            LAST_GROUND_SYMBOL.store(self.symbol_type, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn shortcut(&self) -> char {
        'g'
    }
}

/// `LabeledNodeElm`.
///
/// `nodeNumber` is mutated from `&self` methods (the trait signature for
/// `internal_node_count_with` takes `&self`), so it is a `Cell`.
pub struct LabeledNodeElm {
    pub base: crate::elm::Base,
    pub text: String,
    pub node_number: Cell<NodeRef>,
}

const LN_FLAG_INTERNAL: i32 = 1;
const LN_FLAG_ESCAPE: i32 = 4;

impl LabeledNodeElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = LabeledNodeElm {
            base: crate::elm::Base::at(x, y),
            text: "label".to_string(),
            node_number: Cell::new(0),
        };
        e.base.flags &= LN_FLAG_ESCAPE;
        e
    }

    pub fn undump(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
    ) -> Option<Self> {
        let mut text = toks.next()?;
        if f & LN_FLAG_ESCAPE == 0 {
            // old-style dump before escape/unescape
            while let Some(t) = toks.next() {
                text.push(' ');
                text.push_str(&t);
            }
        } else {
            text = crate::models::unescape(&text);
        }
        Some(LabeledNodeElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            text,
            node_number: Cell::new(0),
        })
    }
}

impl Elm for LabeledNodeElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::LabeledNode
    }
    fn dump_type(&self) -> i32 {
        207
    }

    fn dump(&self) -> String {
        let f = self.base.flags | LN_FLAG_ESCAPE;
        let b = &self.base;
        format!(
            "207 {} {} {} {} {} {}",
            b.x,
            b.y,
            b.x2,
            b.y2,
            f,
            crate::models::escape(&self.text)
        )
    }

    fn post_count(&self) -> usize {
        1
    }

    fn is_wire(&self) -> bool {
        true
    }

    fn voltage_source_count(&self) -> usize {
        1
    }

    fn connection_node_count(&self) -> usize {
        2
    }

    fn connection_node(&self, n: usize) -> NodeRef {
        if n == 0 {
            self.base.nodes[0]
        } else {
            self.node_number.get()
        }
    }

    /// Allocating says "assume a new label", as the original's
    /// `getInternalNodeCount` did when it was called from `allocNodes` before
    /// any element had registered the label.
    fn internal_node_count(&self) -> usize {
        1
    }

    fn internal_node_count_with(&self, labeled: &HashMap<String, NodeRef>) -> usize {
        if let Some(nn) = labeled.get(&self.text) {
            self.node_number.set(*nn);
            0
        } else {
            1
        }
    }

    fn set_node_with(
        &mut self,
        p: usize,
        n: NodeRef,
        labeled: &mut HashMap<String, NodeRef>,
    ) {
        self.base.nodes[p] = n;
        if p == 1 {
            labeled.insert(self.text.clone(), n);
            self.node_number.set(n);
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n = self.node_number.get();
        let n0 = self.base.nodes[0];
        st.stamp_voltage_source(n, n0, self.base.volt_source as usize, 0.0);
        // Not in the original: the post and the label are one signal under two
        // node numbers, and a board's pin traces have to cross it
        // (`crate::pin_trace`).
        st.pin_traces.join(n0, n);
    }

    fn set_current(&mut self, _x: i32, c: f64) {
        self.base.current = -c;
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        -self.base.current
    }

    fn get_voltage_diff(&self) -> f64 {
        self.base.volts[0]
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = self.text.clone();
        arr[1] = format!("I = {}", units::get_current_text(self.get_current()));
        arr[2] = format!("V = {}", units::get_voltage_text(self.base.volts[0]));
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        const CIRCLE_SIZE: f64 = 17.0;
        let (point1, point2) = (self.base.point1, self.base.point2);
        let dn = self.base.dn;
        let lead1 = interp_point(point1, point2, 1.0 - CIRCLE_SIZE / dn);
        self.base.lead1 = lead1;
        let hl = self.needs_highlight(ctx);
        let c = ctx.voltage_color(self.base.volts[0], hl);
        d.set_color(&c);
        draw_thick_line(d, point1, lead1);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.white_color.clone()
        };
        d.set_color(&col);
        let mut str_ = self.text.clone();
        let mut line_over = false;
        if let Some(stripped) = str_.strip_prefix('/') {
            line_over = true;
            str_ = stripped.to_string();
        }
        let (size, bold) = ctx.s.units_font;
        d.set_font(size, bold);
        d.set_text_align_center();
        d.set_text_baseline_middle();
        d.draw_string(&str_, self.base.x2, self.base.y2);
        d.set_text_align_start();
        d.set_text_baseline_alphabetic();
        if line_over {
            let w = ctx.measure(&str_, size, bold);
            let ya = self.base.y2 - size as i32;
            d.draw_line(
                self.base.x2 - (w / 2.0) as i32,
                ya,
                self.base.x2 + (w / 2.0) as i32,
                ya,
            );
        }
        let cur = self.base.current;
        let b = &mut self.base;
        b.curcount = crate::elm::dot_count_add(cur, b.curcount, ctx.s);
        let cc = self.base.curcount;
        self.draw_dots_range(d, ctx, point1, lead1, cc);
        let ps2 = interp_point(point1, point2, 1.0 + 11.0 / dn);
        self.set_bbox_pts(point1, ps2, CIRCLE_SIZE);
        self.draw_posts(d, ctx);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => {
                let mut ei = crate::elm::EditInfo::text("Text", 0.0);
                ei.text = Some(self.text.clone());
                Some(ei)
            }
            1 => Some(crate::elm::EditInfo::checkbox(
                "Internal Node",
                0.0,
                self.base.flags & LN_FLAG_INTERNAL != 0,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            if let Some(t) = ei.text_value() {
                self.text = t;
            }
        }
        if n == 1 {
            if ei.checked() {
                self.base.flags |= LN_FLAG_INTERNAL;
            } else {
                self.base.flags &= !LN_FLAG_INTERNAL;
            }
        }
    }
}

/// `TextElm`.
pub struct TextElm {
    pub base: crate::elm::Base,
    pub text: String,
    pub lines: Vec<String>,
    pub size: i32,
}

const TEXT_FLAG_CENTER: i32 = 1;
const TEXT_FLAG_BAR: i32 = 2;
const TEXT_FLAG_ESCAPE: i32 = 4;

impl TextElm {
    pub fn new(x: i32, y: i32) -> Self {
        TextElm {
            base: crate::elm::Base::at(x, y),
            text: "hello".to_string(),
            lines: vec!["hello".to_string()],
            size: 24,
        }
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let size = toks.next_i32()?;
        let mut text = toks.next()?;
        if f & TEXT_FLAG_ESCAPE == 0 {
            while let Some(t) = toks.next() {
                text.push(' ');
                text.push_str(&t);
            }
            text = text.replace("%2b", "+").replace("%2B", "+");
        } else {
            text = crate::models::unescape(&text);
        }
        let mut e = TextElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
            text,
            lines: Vec::new(),
            size,
        };
        e.split();
        Some(e)
    }

    /// Port of `split()` — `\n` (a one-character escape) breaks a line.
    fn split(&mut self) {
        self.lines.clear();
        let mut sb: Vec<char> = self.text.chars().collect();
        let mut i = 0usize;
        while i < sb.len() {
            let c = sb[i];
            if c == '\\' {
                sb.remove(i);
                if sb.is_empty() {
                    break;
                }
                let c = sb[i];
                if c == 'n' {
                    self.lines.push(sb[..i].iter().collect());
                    sb.drain(0..i + 1);
                    i = 0;
                    continue;
                }
            }
            i += 1;
        }
        self.lines.push(sb.into_iter().collect());
    }
}

impl Elm for TextElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Text
    }
    fn dump_type(&self) -> i32 {
        'x' as i32
    }

    fn dump(&self) -> String {
        let f = self.base.flags | TEXT_FLAG_ESCAPE;
        let b = &self.base;
        format!(
            "x {} {} {} {} {} {} {}",
            b.x,
            b.y,
            b.x2,
            b.y2,
            f,
            self.size,
            crate::models::escape(&self.text)
        )
    }

    fn post_count(&self) -> usize {
        0
    }

    fn is_graphic(&self) -> bool {
        true
    }

    fn is_centered_text(&self) -> bool {
        self.base.flags & TEXT_FLAG_CENTER != 0
    }

    /// `TextElm.drag`: the text is carried along by the pointer. (The
    /// original was handed the raw pointer position; the port's hook gets it
    /// snapped, so text lands on the grid like everything else.)
    fn drag(&mut self, _grid_size: i32, x: i32, y: i32) {
        self.base.x = x;
        self.base.y = y;
        self.base.x2 = x + 16;
        self.base.y2 = y;
        self.set_points();
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = self.needs_highlight(ctx);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&col);
        d.set_font(self.size as f64, false);
        let mut cury = self.base.y;
        let x = self.base.x;
        self.set_bbox(x, self.base.y, x, self.base.y);
        for line in self.lines.clone() {
            let sw = ctx.measure(&line, self.size as f64, false);
            d.draw_string(&line, x, cury);
            if self.base.flags & TEXT_FLAG_BAR != 0 {
                let by = cury - self.size;
                d.draw_line(x, by, x + sw as i32 - 1, by);
            }
            self.adjust_bbox(x, cury - self.size, x + sw as i32, cury + 3);
            cury += self.size + 3;
        }
        // The original also re-centres by reading the canvas width; a headless
        // DisplayList has no canvas, so the element keeps its own x.
        self.base.x2 = self.base.bbox.x + self.base.bbox.width;
        self.base.y2 = self.base.bbox.y + self.base.bbox.height;
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        match n {
            0 => {
                let mut ei = crate::elm::EditInfo::text("Text", 0.0);
                ei.text = Some(self.text.clone());
                Some(ei)
            }
            1 => Some(crate::elm::EditInfo::text("Size", self.size as f64)),
            2 => Some(crate::elm::EditInfo::checkbox(
                "Center",
                0.0,
                self.base.flags & TEXT_FLAG_CENTER != 0,
            )),
            3 => Some(crate::elm::EditInfo::checkbox(
                "Draw Bar On Top",
                0.0,
                self.base.flags & TEXT_FLAG_BAR != 0,
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, _st: &mut State) {
        if n == 0 {
            if let Some(t) = ei.text_value() {
                self.text = t;
                self.split();
            }
        }
        if n == 1 {
            self.size = ei.value as i32;
        }
        if n == 2 {
            if ei.checked() {
                self.base.flags |= TEXT_FLAG_CENTER;
            } else {
                self.base.flags &= !TEXT_FLAG_CENTER;
            }
        }
        if n == 3 {
            if ei.checked() {
                self.base.flags |= TEXT_FLAG_BAR;
            } else {
                self.base.flags &= !TEXT_FLAG_BAR;
            }
        }
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = self.text.clone();
    }

    fn shortcut(&self) -> char {
        't'
    }
}

/// `BoxElm`.
pub struct BoxElm {
    pub base: crate::elm::Base,
}

impl BoxElm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = BoxElm {
            base: crate::elm::Base::at_points(x, y, x, y, 0),
        };
        e.set_bbox(x, y, x, y);
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Self {
        let mut e = BoxElm {
            base: crate::elm::Base::at_points(x1, y1, x2, y2, f),
        };
        e.set_bbox(x1, y1, x2, y2);
        e
    }
}

impl Elm for BoxElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Box
    }
    fn dump_type(&self) -> i32 {
        'b' as i32
    }

    fn post_count(&self) -> usize {
        0
    }

    fn is_graphic(&self) -> bool {
        true
    }

    fn creation_failed(&self) -> bool {
        (self.base.x2 - self.base.x).abs() < 32 || (self.base.y2 - self.base.y).abs() < 32
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (x, y, x2, y2) = (self.base.x, self.base.y, self.base.x2, self.base.y2);
        let hl = self.needs_highlight(ctx);
        let col = if hl {
            ctx.s.select_color.clone()
        } else {
            crate::color::Color::GRAY
        };
        d.set_color(&col);
        self.set_bbox(x, y, x2, y2);
        d.set_line_dash(16.0, 6.0);
        if x < x2 && y < y2 {
            d.draw_rect(x, y, x2 - x, y2 - y);
        } else if x > x2 && y < y2 {
            d.draw_rect(x2, y, x - x2, y2 - y);
        } else if x < x2 && y > y2 {
            d.draw_rect(x, y2, x2 - x, y - y2);
        } else {
            d.draw_rect(x2, y2, x - x2, y - y2);
        }
        d.set_line_dash(0.0, 0.0);
    }

    fn shortcut(&self) -> char {
        '\0'
    }
}

/// `sign()` from `CircuitElm`, used by several elements.
pub fn sign(x: i32) -> i32 {
    isign(x)
}

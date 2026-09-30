// SPDX-License-Identifier: GPL-2.0-or-later
//! An infrared receiver module (VS1838B style) with the remote control that
//! talks to it, as one element.
//!
//! CircuitJS1 has neither; this is an addition for the microcontroller
//! boards. The remote sends the NEC protocol as NEC's (and Renesas')
//! application notes describe it: a 9 ms burst of carrier and a 4.5 ms
//! space, then 32 bits sent least significant first — the address, its
//! complement, the command, its complement — each a 562.5 µs burst followed
//! by a 562.5 µs space for a zero or 1687.5 µs for a one, and a final
//! 562.5 µs burst. While the button stays down it sends a repeat code every
//! 108 ms: a 9 ms burst, a 2.25 ms space and a 562.5 µs burst. The receiver
//! demodulates the 38 kHz carrier: its OUT pin idles high through an
//! internal pull-up and is pulled low for as long as a burst lasts.
//!
//! The receiver and the remote are one element because nothing in a circuit
//! carries light between two elements: the remote is drawn beside the
//! receiver and its buttons are pressed on the canvas ([`Elm::press_at`]),
//! which is not an edit. A sketch times the bursts with `micros()` or
//! `pulseIn` to a few microseconds, far inside a timestep, so the receiver
//! is a [`PinDevice`] whose output edges are timed on the board's clock when
//! a board is on OUT ([`crate::pin_device`]), and on the simulation's clock
//! when not.

use std::collections::VecDeque;

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, NodeRef, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_device::PinDevice;
use crate::pin_trace::PinDrive;
use crate::sim::State;

/// The receiver with its remote. 250, set aside for a separate remote
/// element, is unused: the remote is part of this one.
pub const IR_RECEIVER_DUMP_TYPE: i32 = 249;

/// NEC timing, in nanoseconds.
pub const LEAD_MARK: u64 = 9_000_000;
pub const LEAD_SPACE: u64 = 4_500_000;
pub const REPEAT_SPACE: u64 = 2_250_000;
pub const BIT_MARK: u64 = 562_500;
pub const ZERO_SPACE: u64 = 562_500;
pub const ONE_SPACE: u64 = 1_687_500;
/// From the start of one frame or repeat code to the start of the next.
pub const REPEAT_PERIOD: u64 = 108_000_000;

/// The keys of the common 21-key "Car MP3" remote, by row, with the NEC
/// command each sends (its address is 0x00).
pub const KEYS: [[(&str, u8); 3]; 7] = [
    [("CH-", 0x45), ("CH", 0x46), ("CH+", 0x47)],
    [("|<<", 0x44), (">>|", 0x40), (">||", 0x43)],
    [("-", 0x07), ("+", 0x15), ("EQ", 0x09)],
    [("0", 0x16), ("100+", 0x19), ("200+", 0x0D)],
    [("1", 0x0C), ("2", 0x18), ("3", 0x5E)],
    [("4", 0x08), ("5", 0x1C), ("6", 0x5A)],
    [("7", 0x42), ("8", 0x52), ("9", 0x4A)],
];

/// The bursts of one NEC frame for `address` and `command`, as (start,
/// length) in nanoseconds from the start of the frame.
pub fn frame_marks(address: u8, command: u8) -> Vec<(u64, u64)> {
    let bits = u32::from_le_bytes([address, !address, command, !command]);
    let mut marks = vec![(0, LEAD_MARK)];
    let mut t = LEAD_MARK + LEAD_SPACE;
    for i in 0..32 {
        marks.push((t, BIT_MARK));
        t += BIT_MARK
            + if bits >> i & 1 != 0 {
                ONE_SPACE
            } else {
                ZERO_SPACE
            };
    }
    marks.push((t, BIT_MARK));
    marks
}

/// The bursts of a repeat code, as for [`frame_marks`].
pub fn repeat_marks() -> Vec<(u64, u64)> {
    vec![(0, LEAD_MARK), (LEAD_MARK + REPEAT_SPACE, BIT_MARK)]
}

/// What the receiver hears from the remote, on whichever clock is timing it.
#[derive(Clone, Debug, Default)]
pub struct NecLink {
    /// The button held down, as (address, command).
    held: Option<(u8, u8)>,
    /// Presses whose frames still have to be laid out on a clock.
    pending: VecDeque<(u8, u8)>,
    /// Ticks a second of the clock timing the edges.
    hz: u64,
    /// OUT's edges due, as (tick, low).
    due: VecDeque<(u64, bool)>,
    /// The tick the next repeat code starts, while the button is held.
    next_repeat: Option<u64>,
    /// The tick the last frame or repeat code started.
    last_start: Option<u64>,
    /// OUT is pulled low: a burst is arriving.
    pub low: bool,
    /// Frames and repeat codes sent, and the last frame's code.
    pub frames: u64,
    pub repeats: u64,
    pub last: Option<(u8, u8)>,
}

impl NecLink {
    /// A button goes down.
    pub fn press(&mut self, address: u8, command: u8) {
        self.held = Some((address, command));
        self.pending.push_back((address, command));
    }

    /// The button comes up. A frame under way is finished; no more repeat
    /// codes follow.
    pub fn release(&mut self) {
        self.held = None;
    }

    /// Nothing to send and nothing on its way: a repeat code only comes
    /// while the button is held.
    pub fn idle(&self) -> bool {
        self.pending.is_empty()
            && self.due.is_empty()
            && (self.next_repeat.is_none() || self.held.is_none())
    }

    fn ticks(&self, ns: u64) -> u64 {
        (ns as u128 * self.hz as u128 / 1_000_000_000) as u64
    }

    fn lay_out(&mut self, start: u64, marks: &[(u64, u64)]) {
        for &(at, len) in marks {
            self.due.push_back((start + self.ticks(at), true));
            self.due.push_back((start + self.ticks(at + len), false));
        }
    }

    /// Lay the pending presses out from `now` on a clock of `hz` ticks a
    /// second. Transmissions keep to the remote's 108 ms grid: a press that
    /// follows the last frame or repeat code sooner than that waits for its
    /// slot, so two quick clicks stay two frames a decoder can tell apart.
    pub fn start(&mut self, now: u64, hz: u64) {
        if self.pending.is_empty() {
            return;
        }
        let hz = hz.max(1);
        if hz != self.hz {
            self.last_start = None;
        }
        self.hz = hz;
        while let Some((address, command)) = self.pending.pop_front() {
            let begin = match self.last_start {
                Some(t) => now.max(t + self.ticks(REPEAT_PERIOD)),
                None => now,
            };
            self.last_start = Some(begin);
            self.lay_out(begin, &frame_marks(address, command));
            // Repeat codes follow the latest frame only.
            self.next_repeat = Some(begin + self.ticks(REPEAT_PERIOD));
            self.frames += 1;
            self.last = Some((address, command));
        }
    }

    /// Let everything due by `now` happen.
    pub fn advance(&mut self, now: u64) {
        loop {
            let edge = self.due.front().map(|d| d.0);
            match (edge, self.next_repeat) {
                (Some(t), r) if t <= now && r.map_or(true, |r| t <= r) => {
                    let (_, low) = self.due.pop_front().expect("an edge");
                    self.low = low;
                }
                (_, Some(r)) if r <= now => {
                    if self.held.is_some() && self.pending.is_empty() {
                        self.last_start = Some(r);
                        self.lay_out(r, &repeat_marks());
                        self.next_repeat = Some(r + self.ticks(REPEAT_PERIOD));
                        self.repeats += 1;
                    } else {
                        self.next_repeat = None;
                    }
                }
                _ => break,
            }
        }
    }

    /// The tick of the next thing that happens by itself.
    pub fn next_change(&self) -> Option<u64> {
        let repeat = self.next_repeat.filter(|_| self.held.is_some());
        match (self.due.front().map(|d| d.0), repeat) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Forget everything on its way; keep the counts.
    fn drop_all(&mut self) {
        self.pending.clear();
        self.due.clear();
        self.next_repeat = None;
        self.last_start = None;
        self.low = false;
    }
}

/// Which clock times the link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clock {
    Board,
    /// The simulation's, in nanoseconds.
    Sim,
}

const PITCH: i32 = 16;
const POSTS: usize = 3;
const OUT: usize = 0;
const GND: usize = 1;
const VCC: usize = 2;
const LABELS: [&str; POSTS] = ["OUT", "GND", "VCC"];
const BODY_X: i32 = 16;
const RX_W: i32 = 56;
const RX_TOP: i32 = -16;
const RX_H: i32 = 64;
/// The remote, right of the receiver, and its keys.
const REMOTE_X: i32 = 80;
const REMOTE_TOP: i32 = -16;
const KEY_W: i32 = 26;
const KEY_H: i32 = 20;
const KEY_PITCH_X: i32 = 30;
const KEY_PITCH_Y: i32 = 24;
const KEYS_TOP: i32 = 20;
const REMOTE_W: i32 = 3 * KEY_PITCH_X + 8;
const REMOTE_H: i32 = KEYS_TOP + 7 * KEY_PITCH_Y + 4;

/// The module's pull-up on OUT, the output transistor on, and off.
const R_PULLUP: f64 = 30_000.0;
const R_ON: f64 = 50.0;
const R_OFF: f64 = 1e9;
/// About 0.5 mA from 5 V, and the least supply it works on (2.7 V).
const R_SUPPLY: f64 = 10_000.0;
const MIN_SUPPLY: f64 = 2.7;

/// A VS1838B-style receiver on OUT, GND and VCC, with a remote beside it.
pub struct IrReceiverElm {
    base: Base,
    link: NecLink,
    /// The address the remote sends.
    address: u8,
    clock: Option<Clock>,
    /// A board told the receiver about OUT in its last run.
    served: bool,
    powered: bool,
    /// The key held on the remote, as (row, column).
    key: Option<(usize, usize)>,
}

impl IrReceiverElm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with_address(x, y, 0)
    }

    fn with_address(x: i32, y: i32, address: u8) -> Self {
        let mut e = IrReceiverElm {
            base: Base::at(x, y),
            link: NecLink::default(),
            address,
            clock: None,
            served: false,
            powered: false,
            key: None,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let address = toks.next_i32().unwrap_or(0).clamp(0, 255) as u8;
        let mut e = IrReceiverElm::with_address(x1, y1, address);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn link(&self) -> &NecLink {
        &self.link
    }

    /// Press key (`row`, `col`) of the remote, or let go with `None`.
    pub fn set_key(&mut self, key: Option<(usize, usize)>) {
        match key {
            Some((r, c)) => self.link.press(self.address, KEYS[r][c].1),
            None => self.link.release(),
        }
        self.key = key;
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }

    /// The top-left corner of key (`r`, `c`).
    fn key_origin(&self, r: usize, c: usize) -> Point {
        Point {
            x: self.base.x + REMOTE_X + 4 + c as i32 * KEY_PITCH_X,
            y: self.base.y + REMOTE_TOP + KEYS_TOP + r as i32 * KEY_PITCH_Y,
        }
    }
}

impl PinDevice for IrReceiverElm {
    fn device_nodes(&self) -> Vec<NodeRef> {
        vec![self.base.nodes[OUT]]
    }

    fn pin_driven(&mut self, _pin: usize, _drive: PinDrive, cycle: u64, hz: u64) {
        // The first board run to reach OUT times a press on its own clock.
        self.served = true;
        if self.clock == Some(Clock::Sim) {
            return;
        }
        if self.clock.is_none() && !self.link.pending.is_empty() {
            self.clock = Some(Clock::Board);
        }
        if self.clock == Some(Clock::Board) {
            self.link.start(cycle, hz);
        }
    }

    fn next_change(&self) -> Option<u64> {
        match self.clock {
            Some(Clock::Board) => self.link.next_change(),
            _ => None,
        }
    }

    fn advance_to(&mut self, cycle: u64) {
        if self.clock == Some(Clock::Board) {
            self.link.advance(cycle);
        }
    }

    fn pin_output(&self, _pin: usize) -> PinDrive {
        match (self.powered, self.link.low) {
            (false, _) => PinDrive::Released,
            (true, true) => PinDrive::Low,
            (true, false) => PinDrive::PullUp,
        }
    }
}

impl Elm for IrReceiverElm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::IrReceiver
    }
    fn dump_type(&self) -> i32 {
        IR_RECEIVER_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.address)
    }
    fn post_count(&self) -> usize {
        POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(POSTS - 1);
        self.base.x2 = x + REMOTE_X + REMOTE_W;
        self.base.y2 = y + (POSTS as i32 - 1) * PITCH;
        self.set_bbox(
            x,
            y + REMOTE_TOP,
            x + REMOTE_X + REMOTE_W,
            y + REMOTE_TOP + REMOTE_H,
        );
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[VCC], n[GND], R_SUPPLY);
        st.stamp_resistor(n[OUT], n[VCC], R_PULLUP);
        st.stamp_non_linear(n[OUT]);
    }

    fn do_step(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        let r = if self.pin_output(0) == PinDrive::Low {
            R_ON
        } else {
            R_OFF
        };
        st.stamp_resistor(n[OUT], n[GND], r);
    }

    fn step_finished(&mut self, st: &mut State) {
        self.powered = self.base.volts[VCC] - self.base.volts[GND] > MIN_SUPPLY;
        let served = std::mem::take(&mut self.served);
        if self.clock == Some(Clock::Board) && !served {
            // The board is gone: what it was timing never arrives.
            self.link.drop_all();
            self.clock = None;
        }
        let now = (st.t * 1e9) as u64;
        if self.clock.is_none() && !served && !self.link.pending.is_empty() {
            self.clock = Some(Clock::Sim);
        }
        if self.clock == Some(Clock::Sim) {
            self.link.start(now, 1_000_000_000);
            self.link.advance(now);
        }
        if self.link.idle() && self.clock != Some(Clock::Board) {
            self.clock = None;
        }
    }

    fn pin_device(&mut self) -> Option<&mut dyn PinDevice> {
        Some(self)
    }

    fn press_at(&mut self, x: i32, y: i32) -> bool {
        for r in 0..KEYS.len() {
            for c in 0..3 {
                let o = self.key_origin(r, c);
                if (o.x..o.x + KEY_W).contains(&x) && (o.y..o.y + KEY_H).contains(&y) {
                    self.set_key(Some((r, c)));
                    return true;
                }
            }
        }
        false
    }

    fn release_press(&mut self) {
        self.set_key(None);
    }

    fn reset(&mut self) {
        self.link = NecLink::default();
        self.clock = None;
        self.served = false;
        self.key = None;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "IR receiver and remote".to_string();
        arr[1] = match self.key {
            Some((r, c)) => format!("key {} held", KEYS[r][c].0),
            None => "no key held".to_string(),
        };
        arr[2] = match self.link.last {
            Some((a, c)) => format!("last: address {a:#04x} command {c:#04x}"),
            None => "nothing sent yet".to_string(),
        };
        arr[3] = format!(
            "frames = {}, repeats = {}",
            self.link.frames, self.link.repeats
        );
        if !self.powered {
            arr[4] = "unpowered".to_string();
        }
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        (n == 0).then(|| EditInfo::text("Remote address (0-255)", self.address as f64))
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 && ei.value.is_finite() {
            self.address = ei.value.round().clamp(0.0, 255.0) as u8;
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        for n in 0..POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(
                d,
                p,
                Point {
                    x: x + BODY_X,
                    y: p.y,
                },
            );
        }
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };

        // The receiver: a board with the black dome of the sensor, lit red
        // while a burst arrives.
        d.set_color(&Color::rgb(30, 60, 130));
        d.fill_rect(x + BODY_X, y + RX_TOP, RX_W, RX_H);
        d.set_color(&edge);
        d.draw_rect(x + BODY_X, y + RX_TOP, RX_W, RX_H);
        let dome = if self.link.low && self.powered {
            Color::rgb(200, 40, 40)
        } else {
            Color::rgb(20, 20, 20)
        };
        d.set_color(&dome);
        d.fill_oval(x + BODY_X + 34, y + RX_TOP + 20, 18, 22);

        // The remote.
        let rx = x + REMOTE_X;
        let ry = y + REMOTE_TOP;
        d.set_color(&Color::rgb(35, 35, 40));
        d.fill_rect(rx, ry, REMOTE_W, REMOTE_H);
        d.set_color(&edge);
        d.draw_rect(rx, ry, REMOTE_W, REMOTE_H);
        d.set_color(&Color::rgb(90, 20, 20));
        d.fill_oval(rx + REMOTE_W / 2 - 5, ry + 4, 10, 10);
        d.set_font(9.0, true);
        for (r, row) in KEYS.iter().enumerate() {
            for (c, &(label, _)) in row.iter().enumerate() {
                let o = self.key_origin(r, c);
                let face = match (self.key == Some((r, c)), r) {
                    (true, _) => Color::rgb(120, 120, 130),
                    (false, 0) => Color::rgb(190, 50, 50),
                    (false, 1 | 2) => Color::rgb(60, 110, 190),
                    _ => Color::rgb(80, 80, 88),
                };
                d.set_color(&face);
                d.fill_rect(o.x, o.y, KEY_W, KEY_H);
                d.set_color(&Color::rgb(240, 240, 240));
                let w = ctx.measure(label, 9.0, true) as i32;
                d.draw_string(label, o.x + (KEY_W - w) / 2, o.y + KEY_H / 2 + 4);
            }
        }

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, x + BODY_X + 2, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

pub const OWNED_TYPES: &[i32] = &[IR_RECEIVER_DUMP_TYPE];
pub const OWNED_CLASSES: &[&str] = &["IrReceiverElm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        IR_RECEIVER_DUMP_TYPE => Some(ElmKind::IrReceiver),
        _ => None,
    }
}

pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    _models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    match name {
        "IrReceiverElm" => Some(Box::new(IrReceiverElm::new(x1, y1))),
        _ => None,
    }
}

/// Family entry point for [`crate::elm::registry`]. Tokens are only taken
/// once the type code is known to be this family's.
#[allow(clippy::too_many_arguments)] // mirrors the original's argument list
pub fn create_ce(
    tint: i32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    f: i32,
    toks: &mut Tokens,
    _models: &mut ModelStore,
    _grid_size: i32,
) -> Option<Box<dyn Elm>> {
    match tint {
        IR_RECEIVER_DUMP_TYPE => Some(Box::new(IrReceiverElm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    /// A 1 GHz clock: a tick is a nanosecond.
    const NS: u64 = 1_000_000_000;

    /// Every edge of OUT from `link`, as (tick, low), up to `until`.
    fn edges(link: &mut NecLink, until: u64) -> Vec<(u64, bool)> {
        let mut out = Vec::new();
        while let Some(t) = link.next_change() {
            if t > until {
                break;
            }
            let was = link.low;
            link.advance(t);
            if link.low != was {
                out.push((t, link.low));
            }
        }
        out
    }

    /// The 32 bits an NEC decoder reads from `edges` of a frame, LSB first.
    fn decode(edges: &[(u64, bool)]) -> u32 {
        // Falling, rising (lead mark), falling (lead space), then a rising
        // and a falling edge a bit.
        let mut data = 0u32;
        for i in 0..32 {
            let rise = edges[3 + 2 * i].0;
            let fall = edges[4 + 2 * i].0;
            if fall - rise > 1_000_000 {
                data |= 1 << i;
            }
        }
        data
    }

    #[test]
    fn a_frame_is_the_lead_then_32_bits_lsb_first_and_a_final_burst() {
        // CH- on address 0: 0x00, 0xFF, 0x45, 0xBA, least significant bit
        // first, so the bits read as 0xBA45FF00.
        let mut link = NecLink::default();
        link.press(0x00, 0x45);
        link.release();
        link.start(1000, NS);
        let e = edges(&mut link, u64::MAX);
        assert_eq!(e.len(), 68, "lead: 3 edges; 32 bits: 2 each; final: 1");
        assert_eq!(e[0], (1000, true));
        assert_eq!(e[1], (1000 + 9_000_000, false), "9 ms burst");
        assert_eq!(e[2], (1000 + 13_500_000, true), "4.5 ms space");
        assert_eq!(decode(&e), 0xBA45_FF00);
        // 16 ones and 16 zeros: 32 × 1.125 ms + 16 × 1.125 ms more, then the
        // final 562.5 µs burst.
        assert_eq!(e[67].0, 1000 + 13_500_000 + 54_000_000 + 562_500);
        assert!(!link.low);
        assert!(link.idle(), "released before 108 ms: no repeat");
        assert_eq!((link.frames, link.repeats), (1, 0));
    }

    #[test]
    fn a_held_button_sends_a_repeat_code_every_108_ms() {
        let mut link = NecLink::default();
        link.press(0x00, 0x1C);
        link.start(0, NS);
        let e = edges(&mut link, 250_000_000);
        // The frame, then repeats at 108 and 216 ms: 9 ms, 2.25 ms, 562.5 µs.
        assert_eq!(e.len(), 68 + 4 + 4);
        assert_eq!(
            e[68..72],
            [
                (108_000_000, true),
                (117_000_000, false),
                (119_250_000, true),
                (119_812_500, false)
            ]
        );
        assert_eq!(e[72].0, 216_000_000);
        link.release();
        assert_eq!(edges(&mut link, u64::MAX), []);
        assert!(link.idle());
        assert_eq!(link.repeats, 2);
    }

    #[test]
    fn on_a_16_mhz_clock_a_bit_is_9000_cycles() {
        let mut link = NecLink::default();
        link.press(0x04, 0x4A);
        link.release();
        link.start(0, 16_000_000);
        let e = edges(&mut link, u64::MAX);
        assert_eq!(e[1].0, 144_000, "9 ms");
        assert_eq!(e[4].0 - e[3].0, 9000, "a zero's 562.5 µs space");
        // 0x04, 0xFB, 0x4A, 0xB5.
        let mut data = 0u32;
        for i in 0..32 {
            if e[4 + 2 * i].0 - e[3 + 2 * i].0 > 18_000 {
                data |= 1 << i;
            }
        }
        assert_eq!(data, 0xB54A_FB04);
    }

    #[test]
    fn a_second_press_waits_for_the_next_108_ms_slot() {
        // Clicked 1 ms apart, the second frame starts 108 ms after the
        // first; clicked a second later, it starts at once.
        let mut link = NecLink::default();
        link.press(0, 0x0C);
        link.release();
        link.start(0, NS);
        link.press(0, 0x18);
        link.release();
        link.start(1_000_000, NS);
        let e = edges(&mut link, u64::MAX);
        assert_eq!(e.len(), 136);
        assert_eq!(e[68], (108_000_000, true));
        link.press(0, 0x5E);
        link.release();
        link.start(1_108_000_000, NS);
        assert_eq!(edges(&mut link, u64::MAX)[0], (1_108_000_000, true));
        assert_eq!(link.frames, 3);
    }

    #[test]
    fn keys_press_on_the_remote_and_nothing_else_does() {
        let mut e = IrReceiverElm::new(0, 0);
        // Key "5": row 5, column 1.
        let o = e.key_origin(5, 1);
        assert!(e.press_at(o.x + 5, o.y + 5));
        assert_eq!(e.link.pending, [(0, 0x1C)]);
        e.release_press();
        assert!(e.link.held.is_none());
        assert!(!e.press_at(0, 0), "a post is not a key");
        assert!(!e.press_at(20, 10), "nor is the receiver");
    }

    #[test]
    fn out_idles_pulled_up_and_goes_low_for_a_burst() {
        let mut e = IrReceiverElm::new(0, 0);
        assert_eq!(e.pin_output(0), PinDrive::Released, "unpowered");
        e.powered = true;
        assert_eq!(e.pin_output(0), PinDrive::PullUp);
        e.set_key(Some((0, 0)));
        e.pin_driven(0, PinDrive::Released, 100, 16_000_000);
        assert_eq!(e.next_change(), Some(100));
        e.advance_to(100);
        assert_eq!(e.pin_output(0), PinDrive::Low);
    }

    #[test]
    fn it_is_its_own_kind_reached_by_menu_and_file() {
        let mut e = registry::construct_element("IrReceiverElm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::IrReceiver);
        assert!(registry::is_ported(IR_RECEIVER_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(IR_RECEIVER_DUMP_TYPE),
            Some(ElmKind::IrReceiver)
        );
        assert!(ALL_KINDS.contains(&ElmKind::IrReceiver));
        assert!(is_a(ElmKind::IrReceiver, ElmKind::CircuitElm));
        let mut ei = e.edit_info(0).expect("an address row");
        ei.value = 0x80 as f64;
        e.set_edit_value(0, &ei, &mut State::default());
        let line = e.dump();
        let tail = line.splitn(7, ' ').nth(6).unwrap_or("");
        assert_eq!(tail, "128");
        let mut toks = Tokens::new(tail);
        let (x2, y2) = (e.base().x2, e.base().y2);
        let again = create_ce(
            IR_RECEIVER_DUMP_TYPE,
            0,
            0,
            x2,
            y2,
            0,
            &mut toks,
            &mut ModelStore::default(),
            16,
        )
        .expect("reads back");
        assert_eq!(again.dump(), line);
    }
}

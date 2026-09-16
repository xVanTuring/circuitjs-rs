// SPDX-License-Identifier: GPL-2.0-or-later
//! Shift register chips for microcontroller sketches: the 74HC595.
//!
//! CircuitJS1 has generic SIPO/PISO blocks (`SipoShiftElm`, `PisoShiftElm`)
//! but not the part sketches are written for, so this is an addition modelled
//! on the 74HC595 datasheet (NXP/TI), not a port. What sets it apart from the
//! Java chips is how it hears its inputs: `shiftOut` finishes a whole byte in
//! a few thousand CPU cycles, inside one timestep, so a clock read as a
//! voltage at the step's end never moves. The chip replays the board's pin
//! traces instead ([`crate::pin_trace`]), in cycle order, and falls back to
//! voltages for inputs no board drives — a chip clocked by hand still works.
//!
//! It also traces its own outputs, so a second chip whose DS is wired to this
//! one's Q7S replays the chain in order too. An output change is stamped one
//! cycle after the edge that caused it: the chip's propagation delay, which is
//! what makes the next chip in a chain sample the *old* Q7S on a shared clock
//! edge, as it does on the bench.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, Elm, ElmKind, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_trace::{LogicInputs, OutputTraces, PinDrive};
use crate::sim::State;

/// Next free after the LED packages (220, 221).
pub const HC595_DUMP_TYPE: i32 = 222;

// Posts: the inputs and supply down the left edge, the outputs down the right.
const POSTS: usize = 16;
const DS: usize = 0;
const SHCP: usize = 1;
const STCP: usize = 2;
const MR: usize = 3;
const OE: usize = 4;
const VCC: usize = 5;
const GND: usize = 6;
const Q0: usize = 7;
const OUTPUTS: usize = 9; // Q0..Q7, then Q7S
const LABELS: [&str; POSTS] = [
    "DS", "SHCP", "STCP", "MR", "OE", "VCC", "GND", "Q0", "Q1", "Q2", "Q3", "Q4", "Q5", "Q6", "Q7",
    "Q7S",
];
const LEFT_ROWS: usize = 7;

/// The inputs in replay order. Level inputs come before the clocks, so data
/// set on the same cycle as a clock edge is in place for it; and the storage
/// clock comes before the shift clock, so with the two tied together the
/// storage register takes the shift register as it was before the shift.
const INPUT_POSTS: [usize; 5] = [DS, MR, OE, STCP, SHCP];
const IN_DS: usize = 0;
const IN_MR: usize = 1;
const IN_OE: usize = 2;
const IN_STCP: usize = 3;
const IN_SHCP: usize = 4;

const PITCH: i32 = 16;
const WIDTH: i32 = 6 * PITCH;

/// A 74HC output against the rail, roughly: enough to light an LED through
/// its resistor without pretending to be ideal.
const R_OUT: f64 = 25.0;
const R_OFF: f64 = 1e8;
/// Inputs are CMOS gates: a large resistance to ground keeps an unwired one
/// from floating the matrix.
const R_IN: f64 = 1e8;
/// What the chip draws from its supply, and the supply it needs to run.
const R_SUPPLY: f64 = 100_000.0;
const MIN_SUPPLY: f64 = 2.0;

/// The two registers, on their own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hc595 {
    /// Stage 0 is bit 0; Q7S shows bit 7.
    pub shift: u8,
    /// What Q0..Q7 show.
    pub storage: u8,
}

impl Hc595 {
    /// One input changed; `levels` are all five inputs after the change.
    fn apply(&mut self, input: usize, rising: bool, levels: [bool; 5]) {
        // MR is asynchronous and active low: while it is low the shift
        // register is held clear, and a shift clock does nothing.
        if !levels[IN_MR] {
            self.shift = 0;
        }
        match input {
            IN_SHCP if rising && levels[IN_MR] => {
                self.shift = (self.shift << 1) | u8::from(levels[IN_DS]);
            }
            IN_STCP if rising => self.storage = self.shift,
            _ => {}
        }
    }

    fn serial_out(&self) -> bool {
        self.shift & 0x80 != 0
    }
}

/// A 74HC595: eight latched outputs and a serial output from three pins.
pub struct Hc595Elm {
    base: Base,
    logic: Hc595,
    inputs: LogicInputs,
    levels: [bool; 5],
    outputs: OutputTraces,
    powered: bool,
    /// GND and VCC as last sampled; the outputs drive between them.
    rail: (f64, f64),
    /// Voltage source per output, and the current through it.
    vs: [i32; OUTPUTS],
    out_current: [f64; OUTPUTS],
    /// Where the next published output trace starts.
    span_from: u64,
}

impl Hc595Elm {
    pub fn new(x: i32, y: i32) -> Self {
        let mut e = Hc595Elm {
            base: Base::at(x, y),
            logic: Hc595::default(),
            inputs: LogicInputs::new(INPUT_POSTS.len()),
            levels: [false; 5],
            outputs: OutputTraces::new(OUTPUTS),
            powered: false,
            rail: (0.0, 0.0),
            vs: [-1; OUTPUTS],
            out_current: [0.0; OUTPUTS],
            span_from: 0,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, _toks: &mut Tokens) -> Option<Self> {
        let mut e = Hc595Elm::new(x1, y1);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn registers(&self) -> Hc595 {
        self.logic
    }

    fn post_point(&self, n: usize) -> Point {
        let (col, row) = if n < LEFT_ROWS {
            (0, n)
        } else {
            (WIDTH, n - Q0)
        };
        Point {
            x: self.base.x + col,
            y: self.base.y + row as i32 * PITCH,
        }
    }

    /// What output `k` does now: Q0..Q7 show the storage register unless OE
    /// is high; Q7S always shows stage 7; nothing drives without a supply.
    fn drive(&self, k: usize) -> PinDrive {
        if !self.powered || (k < 8 && self.levels[IN_OE]) {
            return PinDrive::Released;
        }
        let high = if k < 8 {
            self.logic.storage & (1 << k) != 0
        } else {
            self.logic.serial_out()
        };
        if high {
            PinDrive::High
        } else {
            PinDrive::Low
        }
    }

    fn note_outputs(&mut self, cycle: Option<u64>) {
        for k in 0..OUTPUTS {
            let d = self.drive(k);
            self.outputs.set(k, cycle, d);
        }
    }
}

impl Elm for Hc595Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Hc595
    }
    fn dump_type(&self) -> i32 {
        HC595_DUMP_TYPE
    }
    fn post_count(&self) -> usize {
        POSTS
    }
    fn internal_node_count(&self) -> usize {
        OUTPUTS
    }
    fn voltage_source_count(&self) -> usize {
        OUTPUTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(POSTS - 1))
    }
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(POSTS - 1);
        self.base.x2 = x + WIDTH;
        self.base.y2 = y + (OUTPUTS as i32 - 1) * PITCH;
        self.set_bbox(x, y - PITCH / 2, x + WIDTH, y + OUTPUTS as i32 * PITCH + 8);
    }

    fn set_voltage_source(&mut self, j: usize, vs: i32) {
        if let Some(slot) = self.vs.get_mut(j) {
            *slot = vs;
        }
    }

    fn set_current(&mut self, vn: i32, c: f64) {
        for k in 0..OUTPUTS {
            if self.vs[k] == vn {
                self.out_current[k] = c;
            }
        }
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n: usize) -> bool {
        n >= Q0
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n >= Q0 {
            self.out_current[n - Q0]
        } else {
            0.0
        }
    }

    fn stamp(&mut self, st: &mut State) {
        for p in INPUT_POSTS {
            st.stamp_resistor(self.base.nodes[p], 0, R_IN);
        }
        st.stamp_resistor(self.base.nodes[VCC], self.base.nodes[GND], R_SUPPLY);
        for k in 0..OUTPUTS {
            let vs = self.vs[k];
            if vs < 0 {
                continue;
            }
            let internal = self.base.nodes[POSTS + k];
            st.stamp_voltage_source_dynamic(0, internal, vs as usize);
            st.stamp_non_linear(internal);
            st.stamp_non_linear(self.base.nodes[Q0 + k]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let (gnd, vcc) = self.rail;
        for k in 0..OUTPUTS {
            let vs = self.vs[k];
            if vs < 0 {
                continue;
            }
            let (v, r) = match self.drive(k) {
                PinDrive::High => (vcc, R_OUT),
                PinDrive::Low => (gnd, R_OUT),
                PinDrive::PullUp | PinDrive::Released => (gnd, R_OFF),
            };
            let internal = self.base.nodes[POSTS + k];
            st.update_voltage_source(0, internal, vs as usize, v);
            st.stamp_resistor(internal, self.base.nodes[Q0 + k], r);
        }
    }

    fn start_iteration(&mut self, st: &mut State) {
        let nodes = INPUT_POSTS.map(|p| self.base.nodes[p]);
        LogicInputs::watch(&mut st.pin_traces, &nodes);
        // A chip that is being fed traces publishes traces of its outputs
        // every step, so it says so; one clocked by voltages publishes none.
        if nodes.iter().any(|&n| st.pin_traces.announced(n)) {
            for k in 0..OUTPUTS {
                st.pin_traces.announce(self.base.nodes[Q0 + k]);
            }
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        let gnd = self.base.volts[GND];
        let vcc = self.base.volts[VCC];
        self.rail = (gnd, vcc);
        let powered = vcc - gnd > MIN_SUPPLY;
        let threshold = if powered { (vcc - gnd) / 2.0 } else { 2.5 };

        let nodes = INPUT_POSTS.map(|p| self.base.nodes[p]);
        let volts = INPUT_POSTS.map(|p| self.base.volts[p] - gnd);
        let edges = self
            .inputs
            .step(&mut st.pin_traces, &nodes, &volts, threshold);

        if powered != self.powered {
            self.powered = powered;
            if !powered {
                self.logic = Hc595::default();
            }
            self.note_outputs(None);
        }
        for e in edges {
            let rising = e.high && !self.levels[e.input];
            self.levels[e.input] = e.high;
            if self.powered {
                self.logic.apply(e.input, rising, self.levels);
            }
            // One cycle of propagation delay; see the module comment.
            self.note_outputs(e.cycle.map(|c| c + 1));
        }

        // Trace the outputs over the span the inputs were replayed across, so
        // a chip wired to them can replay them in turn.
        match self.inputs.reached() {
            Some(to) => {
                let out_nodes: Vec<i32> = (0..OUTPUTS).map(|k| self.base.nodes[Q0 + k]).collect();
                let from = self.span_from.min(to);
                self.outputs
                    .publish(&mut st.pin_traces, &out_nodes, from, to, self.inputs.hz());
                self.span_from = to;
            }
            None => {
                self.outputs.discard();
                self.span_from = 0;
            }
        }
    }

    fn reset(&mut self) {
        self.logic = Hc595::default();
        self.inputs = LogicInputs::new(INPUT_POSTS.len());
        self.levels = [false; 5];
        self.outputs = OutputTraces::new(OUTPUTS);
        self.powered = false;
        self.span_from = 0;
        self.out_current = [0.0; OUTPUTS];
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "74HC595 shift register".to_string();
        arr[1] = format!("shift register = {:08b}", self.logic.shift);
        arr[2] = format!("storage register = {:08b}", self.logic.storage);
        arr[3] = if !self.powered {
            "unpowered".to_string()
        } else if self.levels[IN_OE] {
            "outputs off (OE high)".to_string()
        } else {
            "outputs on".to_string()
        };
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let body_top = y - PITCH / 2;
        let body_h = OUTPUTS as i32 * PITCH;

        for n in 0..POSTS {
            let p = self.post_point(n);
            let inner = if n < LEFT_ROWS {
                p.x + PITCH
            } else {
                p.x - PITCH
            };
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: inner, y: p.y });
        }

        d.set_color(&Color::rgb(40, 40, 40));
        d.fill_rect(x + PITCH, body_top, WIDTH - 2 * PITCH, body_h);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + PITCH, body_top, WIDTH - 2 * PITCH, body_h);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in LABELS.iter().enumerate() {
            let p = self.post_point(n);
            if n < LEFT_ROWS {
                d.draw_string(label, p.x + PITCH + 3, p.y + 3);
            } else {
                let w = ctx.measure(label, 8.0, false) as i32;
                d.draw_string(label, p.x - PITCH - 3 - w, p.y + 3);
            }
            crate::elm::draw_post(d, p, &white);
        }
        d.set_font(9.0, false);
        d.draw_string("74HC595", x + PITCH, body_top + body_h + 12);
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[HC595_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["Hc595Elm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    (tint == HC595_DUMP_TYPE).then_some(ElmKind::Hc595)
}

pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    _models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    (name == "Hc595Elm").then(|| Box::new(Hc595Elm::new(x1, y1)) as Box<dyn Elm>)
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
    if tint != HC595_DUMP_TYPE {
        return None;
    }
    Some(Box::new(Hc595Elm::undump(x1, y1, x2, y2, f, toks)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    fn levels(ds: bool, mr: bool, stcp: bool, shcp: bool) -> [bool; 5] {
        let mut l = [false; 5];
        l[IN_DS] = ds;
        l[IN_MR] = mr;
        l[IN_STCP] = stcp;
        l[IN_SHCP] = shcp;
        l
    }

    #[test]
    fn a_shift_clock_moves_ds_into_stage_zero_and_everything_up_one() {
        let mut r = Hc595 {
            shift: 0b0100_0001,
            storage: 0,
        };
        r.apply(IN_SHCP, true, levels(true, true, false, true));
        assert_eq!(r.shift, 0b1000_0011);
        assert!(r.serial_out());
        // A falling shift clock does nothing; a storage clock copies.
        r.apply(IN_SHCP, false, levels(true, true, false, false));
        r.apply(IN_STCP, true, levels(true, true, true, false));
        assert_eq!(
            r,
            Hc595 {
                shift: 0b1000_0011,
                storage: 0b1000_0011
            }
        );
    }

    #[test]
    fn master_reset_holds_the_shift_register_clear_but_not_the_storage() {
        let mut r = Hc595 {
            shift: 0xFF,
            storage: 0xAA,
        };
        r.apply(IN_MR, false, levels(true, false, false, false));
        assert_eq!(
            r,
            Hc595 {
                shift: 0,
                storage: 0xAA
            }
        );
        r.apply(IN_SHCP, true, levels(true, false, false, true));
        assert_eq!(r.shift, 0, "no shifting while MR is low");
    }

    #[test]
    fn it_is_its_own_kind_reached_by_menu_and_file() {
        let e = registry::construct_element("Hc595Elm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Hc595);
        assert!(registry::is_ported(HC595_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(HC595_DUMP_TYPE),
            Some(ElmKind::Hc595)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Hc595));
        assert!(!is_a(ElmKind::Hc595, ElmKind::ChipElm));
        assert_eq!(e.post_count(), 16);
        assert_eq!(e.dump(), "222 0 0 96 128 0");
        assert_eq!((e.post(5).x, e.post(5).y), (0, 80), "VCC");
        assert_eq!((e.post(15).x, e.post(15).y), (96, 128), "Q7S");
    }
}

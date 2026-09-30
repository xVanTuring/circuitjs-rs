// SPDX-License-Identifier: GPL-2.0-or-later
//! The Arduino Uno: an ATmega328P core behind the Uno's 28 header pins.
//!
//! CircuitJS1 (the reference this project ports) has **no microcontroller
//! element** — this file and [`crate::avr`] are original additions, so there
//! is no Java source to follow. The design deliberately reuses the port's
//! established machinery for digital chips instead of inventing new
//! plumbing:
//!
//! * Every programmable pin is a voltage source driving an internal node
//!   through a series resistor (the tri-state pattern from `ChipElm`'s custom
//!   logic and `SRAMElm`). The source count never changes, so a `DDRx` write
//!   cannot invalidate the matrix mid-run: an output closes the resistor
//!   (1 Ω, the SRAM precedent), an input opens it to 1e8 Ω, and an input with
//!   the PORT bit set — the AVR's pull-up — sits at 40 kΩ to 5 V.
//! * Logic thresholds are the simulator's existing 2.5 V, matching gates and
//!   chips, not the datasheet's VIH/VIL.
//! * The core advances exactly once per accepted timestep in
//!   [`Elm::run_firmware`], which the simulation calls after every element's
//!   `step_finished` — `do_step` runs many times per timestep when the
//!   solver iterates, and the CPU must not. [`Elm::do_step`] only re-reads
//!   the (stable) PORT/DDRx bytes, so it stays idempotent per iteration.
//! * Simulation time is the time base: `cycles_per_step` cycles run per
//!   timestep. At the default 5 µs timestep that is 80 cycles ≈ the real
//!   16 MHz *in simulation time*; since the simulator itself runs far slower
//!   than wall-clock, firmware looks slow-motion against the user's clock —
//!   raise `max_time_step` or `cycles_per_step` for firmware-centric circuits.
//!   This is a deliberate deviation, recorded in README/ARCHITECTURE.
//!
//! The firmware travels in the circuit file itself as a single base64 token
//! (same carrier as `CustomLogicModel`'s escaped program text), so save,
//! load, deep links, undo and clipboard all carry the sketch's machine code
//! through the one existing file-format path.

use crate::avr::{self, Avr, HexImage};
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, Elm, ElmKind, NodeRef, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_device::{PinDevice, Wiring};
use crate::pin_trace::{PinDrive, PinEdge, PinTrace};
use crate::sim::State;

/// Reserved by upstream CircuitJS for `OhmMeterElm` in Java, but this port
/// never used it; new types must not reuse an existing code, and this one is
/// free on both sides.
pub const ARDUINO_UNO_DUMP_TYPE: i32 = 217;
/// The first code free after the parts and boards of 2026-10 (243, 244).
pub const ARDUINO_NANO_DUMP_TYPE: i32 = 245;

/// Uno header pins, in element order: the 14 digital pins on the left edge,
/// then the analog and power pins on the right edge (matching the physical
/// board's two long headers).
pub const POST_COUNT: usize = 28;
/// Driven pins: the 20 I/O pins plus RESET's pull-up. Each owns one voltage
/// source and one internal node. Every board here has the same set.
const N_DRIVE: usize = 21;
const PITCH: i32 = 16;

/// What sets one ATmega328P board apart from another: its headers. The
/// chip, and so the drive set and its port bits ([`DRIVE_IO`]), is the same.
pub struct Board {
    pub dump_type: i32,
    pub class_name: &'static str,
    pub kind: ElmKind,
    pub name: &'static str,
    /// Posts down each side: the left column is posts `0..rows`.
    rows: usize,
    width: i32,
    labels: &'static [&'static str],
    /// Which post each drive pin sits on: D0..D13, A0..A5, then RESET.
    drive_post: [usize; N_DRIVE],
    aref_post: usize,
    /// Analog-only inputs (the Nano's A6 and A7): ADC channel and post.
    adc_only: &'static [(usize, usize)],
    /// A second RESET post, tied to the first on the board.
    reset_twin: Option<usize>,
}

impl Board {
    fn post_count(&self) -> usize {
        self.labels.len()
    }

    fn height(&self) -> i32 {
        PITCH * (self.rows as i32 + 1)
    }

    /// A4 (PC4/SDA) and A5 (PC5/SCL): the two-wire bus is keyed by these
    /// posts, so a display has to be wired to them to hear anything. See
    /// [`crate::i2c`].
    fn sda_post(&self) -> usize {
        self.drive_post[18]
    }

    fn scl_post(&self) -> usize {
        self.drive_post[19]
    }
}

/// The Uno R3: the digital header down the left, the analog and power
/// headers down the right.
pub static UNO: Board = Board {
    dump_type: ARDUINO_UNO_DUMP_TYPE,
    class_name: "ArduinoUnoElm",
    kind: ElmKind::ArduinoUno,
    name: "Arduino Uno",
    rows: 14,
    width: 176,
    labels: &[
        "D0", "D1", "D2", "D3", "D4", "D5", "D6", "D7", "D8", "D9", "D10", "D11", "D12", "D13",
        "AREF", "A0", "A1", "A2", "A3", "A4", "A5", "IOREF", "RST", "3V3", "5V", "GND", "GND",
        "VIN",
    ],
    drive_post: [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19, 20, 22,
    ],
    aref_post: 14,
    adc_only: &[],
    reset_twin: None,
};

/// The Arduino Nano (ATmega328P), USB at the top: TX, RX, RST, GND and
/// D2..D12 down the left; D13, 3V3, AREF, A0..A7, 5V, RST, GND and VIN down
/// the right. A6 and A7 are analog inputs only. The two RST pins are the
/// same net.
pub static NANO: Board = Board {
    dump_type: ARDUINO_NANO_DUMP_TYPE,
    class_name: "ArduinoNanoElm",
    kind: ElmKind::ArduinoNano,
    name: "Arduino Nano",
    rows: 15,
    width: 128,
    labels: &[
        "TX", "RX", "RST", "GND", "D2", "D3", "D4", "D5", "D6", "D7", "D8", "D9", "D10", "D11",
        "D12", "D13", "3V3", "AREF", "A0", "A1", "A2", "A3", "A4", "A5", "A6", "A7", "5V", "RST",
        "GND", "VIN",
    ],
    drive_post: [
        1, 0, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 18, 19, 20, 21, 22, 23, 2,
    ],
    aref_post: 17,
    adc_only: &[(6, 24), (7, 25)],
    reset_twin: Some(27),
};

/// The ATmega328P boards this family builds.
static BOARDS: [&Board; 2] = [&UNO, &NANO];

/// The tie between the Nano's two RESET posts.
const R_RESET_TWIN: f64 = 1.0;

/// `5V` logic level, as everywhere in the simulator's digital family.
const HIGH_V: f64 = 5.0;
/// The simulator's universal logic threshold (see `GateElm`).
const THRESHOLD: f64 = 2.5;
/// Series resistances of the pin model: driven / pull-up / released.
const R_DRIVE: f64 = 1.0;
const R_PULLUP: f64 = 40_000.0;
const R_RESET_PULLUP: f64 = 20_000.0;
const R_FLOAT: f64 = 1e8;

/// Default firmware execution rate: 16 MHz against the default 5 µs
/// maximum timestep.
pub const DEFAULT_CYCLES_PER_STEP: i64 = 80;

/// The Uno's crystal. The core only counts cycles; this is what a pin trace
/// needs to turn them into firmware time.
pub const F_CPU: u64 = 16_000_000;

/// (port index 0=B 1=C 2=D, bit) for each of the first 20 drive pins, in
/// drive order — Uno D0..D13 then A0..A5.
const DRIVE_IO: [(usize, u8); N_DRIVE - 1] = [
    (2, 0), // D0  PD0
    (2, 1), // D1  PD1
    (2, 2), // D2  PD2
    (2, 3), // D3  PD3
    (2, 4), // D4  PD4
    (2, 5), // D5  PD5
    (2, 6), // D6  PD6
    (2, 7), // D7  PD7
    (0, 0), // D8  PB0
    (0, 1), // D9  PB1
    (0, 2), // D10 PB2
    (0, 3), // D11 PB3
    (0, 4), // D12 PB4
    (0, 5), // D13 PB5
    (1, 0), // A0  PC0
    (1, 1), // A1  PC1
    (1, 2), // A2  PC2
    (1, 3), // A3  PC3
    (1, 4), // A4  PC4
    (1, 5), // A5  PC5
];

/// What I/O pin `p` (an index into [`DRIVE_IO`]) does, as the core's
/// registers have it.
fn board_drive(avr: &Avr, p: usize) -> PinDrive {
    let (port, bit) = DRIVE_IO[p];
    PinDrive::from_bits(
        avr.pin_ddr(port) & (1 << bit) != 0,
        avr.pin_level(port, bit),
    )
}

/// One header pin's drawn geometry, recomputed by [`ArduinoElm::set_points`].
#[derive(Clone, Copy)]
struct PinGeom {
    post: Point,
    stub: Point,
    label: Point,
}

/// An Arduino Uno carrying an ATmega328P.
pub struct ArduinoElm {
    pub base: Base,
    /// Which board this is.
    board: &'static Board,
    pub avr: Avr,
    /// The firmware as carried in the circuit file: raw program bytes and
    /// the flash byte address they load at. `dump` writes this verbatim, so
    /// it — not the live flash — is the round-trip fixed point.
    pub image: Vec<u8>,
    pub image_start: u32,
    /// Instruction cycles executed per accepted timestep.
    pub cycles_per_step: i64,
    pins: Vec<PinGeom>,
    /// Source index (from the analyzer) per drive pin.
    drive_vs: [i32; N_DRIVE],
    /// Solved current through each drive pin's source, and the running
    /// current-dot count for the drawing.
    drive_current: [f64; N_DRIVE],
    drive_curcount: [f64; N_DRIVE],
    /// Latched reset: the core holds (and re-arms) while RESET is below 1 V.
    in_reset: bool,
    /// What each I/O pin was doing when the core's pin log was last replayed,
    /// in drive order: where the next published trace starts.
    pin_drive: [PinDrive; N_DRIVE - 1],
    /// Where this board has read the serial line on D0 up to
    /// ([`crate::uart`]), and the frames it could not make out.
    uart_cursor: u64,
    framing_errors: u32,
}

impl ArduinoElm {
    fn blank(board: &'static Board, base: Base) -> Self {
        let mut e = ArduinoElm {
            base,
            board,
            avr: Avr::new(),
            image: Vec::new(),
            image_start: 0,
            cycles_per_step: DEFAULT_CYCLES_PER_STEP,
            pins: vec![
                PinGeom {
                    post: Point { x: 0, y: 0 },
                    stub: Point { x: 0, y: 0 },
                    label: Point { x: 0, y: 0 }
                };
                board.post_count()
            ],
            drive_vs: [-1; N_DRIVE],
            drive_current: [0.0; N_DRIVE],
            drive_curcount: [0.0; N_DRIVE],
            in_reset: false,
            pin_drive: [PinDrive::Released; N_DRIVE - 1],
            uart_cursor: 0,
            framing_errors: 0,
        };
        e.base.no_diagonal = true;
        e
    }

    /// An Uno anchored at (`x`, `y`).
    pub fn new(x: i32, y: i32) -> Self {
        Self::new_board(&UNO, x, y)
    }

    pub fn new_board(board: &'static Board, x: i32, y: i32) -> Self {
        let mut e = Self::blank(board, Base::at(x, y));
        e.avr.reset_cpu();
        e.set_points();
        e.alloc_nodes();
        e
    }

    /// An Uno from its dump line.
    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        Self::undump_board(&UNO, x1, y1, x2, y2, f, toks)
    }

    #[allow(clippy::too_many_arguments)] // `undump` plus the board
    pub fn undump_board(
        board: &'static Board,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        f: i32,
        toks: &mut Tokens,
    ) -> Option<Self> {
        let mut e = Self::blank(board, Base::at_points(x1, y1, x2, y2, f));
        // Tail fields, each optional: older or hand-trimmed lines fall back
        // to the defaults instead of skipping the element.
        if let Some(c) = toks.next_i32() {
            e.cycles_per_step = i64::from(c).max(0);
        }
        if let Some(s) = toks.next_i32() {
            e.image_start = u32::try_from(s).unwrap_or(0);
        }
        if let Some(t) = toks.next() {
            if t != "-" {
                if let Some(bytes) = avr::b64_decode(&t) {
                    e.image = bytes;
                }
            }
        }
        e.avr.reset_cpu();
        if !e.image.is_empty() {
            e.avr.load_program(&HexImage {
                start: e.image_start,
                bytes: e.image.clone(),
            });
        }
        e.set_points();
        Some(e)
    }

    /// Parse Intel HEX and make it the element's program, replacing any
    /// previous firmware. This is the host's (wasm's) entry point for
    /// "upload a sketch".
    pub fn set_firmware_hex(&mut self, hex: &str) -> Result<(), String> {
        let img = avr::parse_hex(hex).map_err(|e| e.to_string())?;
        self.image_start = img.start;
        self.image = img.bytes;
        self.avr.load_program(&HexImage {
            start: self.image_start,
            bytes: self.image.clone(),
        });
        Ok(())
    }

    pub fn firmware_loaded(&self) -> bool {
        !self.image.is_empty()
    }

    /// The drive state of every programmable pin, as (high, driven) pairs in
    /// drive order — for tests and the web inspector.
    pub fn pin_debug(&self) -> [(bool, bool); N_DRIVE] {
        let mut out = [(false, false); N_DRIVE];
        for i in 0..N_DRIVE - 1 {
            let (port, bit) = DRIVE_IO[i];
            let ddr = self.avr.pin_ddr(port) & (1 << bit) != 0;
            let high = self.avr.pin_level(port, bit);
            out[i] = (high, ddr);
        }
        out
    }

    /// Text the sketch has printed since the last call, for a host console.
    pub fn serial_output(&self) -> &[u8] {
        self.avr.serial_output()
    }

    /// Collect the sketch's serial output, emptying the buffer.
    pub fn take_serial(&mut self) -> Vec<u8> {
        self.avr.take_serial()
    }

    /// Feed bytes to the sketch as serial input.
    pub fn serial_write_in(&mut self, bytes: &[u8]) {
        self.avr.serial_write_in(bytes);
    }

    /// The solver voltage currently applied to header post `p` (for tests).
    fn post_volts(&self, p: usize) -> f64 {
        self.base.volts.get(p).copied().unwrap_or(0.0)
    }

    /// One step's worth of cycles. With no part answering on the board's
    /// pins that is a plain run; otherwise the core runs attended
    /// ([`crate::pin_device`]): every change to a pin a part is on goes to
    /// the parts on it, the core stops when a part has an output change of
    /// its own coming, and after either the input bits are set from what is
    /// on the wire.
    fn run_core(&mut self, st: &State, devices: &mut [&mut dyn PinDevice]) {
        let budget = self.cycles_per_step as u64;
        let board_nodes: Vec<NodeRef> = self.board.drive_post[..N_DRIVE - 1]
            .iter()
            .map(|&p| self.base.nodes[p])
            .collect();
        let Some(mut wiring) = Wiring::new(&board_nodes, devices, |n| st.pin_traces.canonical(n))
        else {
            self.avr.run(budget);
            return;
        };

        let pins = wiring.board_pins();
        let mut watch = [0u8; 3];
        for &p in &pins {
            let (port, bit) = DRIVE_IO[p];
            watch[port] |= 1 << bit;
        }
        let settled: Vec<bool> = (0..N_DRIVE - 1)
            .map(|i| self.post_volts(self.board.drive_post[i]) > THRESHOLD)
            .collect();
        let mut first = true;

        self.avr.run_attended(budget, watch, |avr, changes| {
            let now = avr.cycle_stamp();
            // What the firmware did to the pins parts are on, in order; when
            // the run begins, where each of them stands.
            if std::mem::take(&mut first) {
                for &p in &pins {
                    wiring.board_drove(devices, p, board_drive(avr, p), now, F_CPU);
                }
            }
            for change in changes {
                for &p in &pins {
                    let (port, bit) = DRIVE_IO[p];
                    if port == change.port {
                        let drive = PinDrive::from_bits(
                            change.ddr & (1 << bit) != 0,
                            change.level & (1 << bit) != 0,
                        );
                        wiring.board_drove(devices, p, drive, change.cycle, F_CPU);
                    }
                }
            }
            wiring.settle(devices, now, F_CPU);
            // What is on the wire now.
            for &p in &pins {
                let high = wiring.level(devices, p, settled[p]);
                let (port, bit) = DRIVE_IO[p];
                let cur = avr.read_data(crate::avr::DATA_PIN[port]);
                let next = if high {
                    cur | (1 << bit)
                } else {
                    cur & !(1 << bit)
                };
                avr.sync_pins(port, next);
            }
            wiring.next_change(devices)
        });
    }

    /// Replay the core's pin log from `from` to `to` (cycle stamps) and hand
    /// each watched pin's part of it to [`crate::pin_trace`].
    ///
    /// Every pin's drive is followed through the log whether or not anyone is
    /// watching, so a trace that starts later still starts from the right
    /// state.
    fn publish_pin_traces(&mut self, st: &mut State, from: u64, to: u64) {
        let changes = self.avr.take_pin_changes();
        let watched: Vec<usize> = (0..N_DRIVE - 1)
            .filter(|&i| {
                st.pin_traces
                    .watched(self.base.nodes[self.board.drive_post[i]])
            })
            .collect();
        let mut traces: Vec<PinTrace> = watched
            .iter()
            .map(|&i| PinTrace {
                from,
                to,
                hz: F_CPU,
                start: self.pin_drive[i],
                edges: Vec::new(),
            })
            .collect();

        for change in &changes {
            for (i, &(port, bit)) in DRIVE_IO.iter().enumerate() {
                if port != change.port {
                    continue;
                }
                let drive = PinDrive::from_bits(
                    change.ddr & (1 << bit) != 0,
                    change.level & (1 << bit) != 0,
                );
                if drive == self.pin_drive[i] {
                    continue;
                }
                self.pin_drive[i] = drive;
                if let Some(k) = watched.iter().position(|&w| w == i) {
                    // A change the host made between steps (a reset, a new
                    // sketch) belongs at the start of this span.
                    traces[k].edges.push(PinEdge {
                        cycle: change.cycle.max(from),
                        drive,
                    });
                }
            }
        }

        for (trace, i) in traces.into_iter().zip(watched) {
            st.pin_traces
                .publish(self.base.nodes[self.board.drive_post[i]], trace);
        }
    }
}

impl Elm for ArduinoElm {
    fn base(&self) -> &Base {
        &self.base
    }

    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }

    fn kind(&self) -> ElmKind {
        self.board.kind
    }

    fn dump_type(&self) -> i32 {
        self.board.dump_type
    }

    fn dump(&self) -> String {
        let payload = if self.image.is_empty() {
            "-".to_string()
        } else {
            avr::b64_encode(&self.image)
        };
        format!(
            "{} {} {} {payload}",
            self.dump_base(),
            self.cycles_per_step,
            self.image_start
        )
    }

    fn post_count(&self) -> usize {
        self.board.post_count()
    }

    fn resizable(&self) -> bool {
        false
    }

    fn internal_node_count(&self) -> usize {
        N_DRIVE
    }

    fn voltage_source_count(&self) -> usize {
        N_DRIVE
    }

    fn post(&self, n: usize) -> Point {
        self.pins.get(n).map(|p| p.post).unwrap_or(self.base.point1)
    }

    fn set_points(&mut self) {
        let x = self.base.x;
        let y = self.base.y;
        let b = self.board;
        for i in 0..b.post_count() {
            let side = (i / b.rows) as i32; // 0 = left column, 1 = right column
            let row = (i % b.rows) as i32;
            let px = x + side * b.width;
            let py = y + PITCH + row * PITCH;
            let into = if side == 0 { 1 } else { -1 };
            self.pins[i] = PinGeom {
                post: Point { x: px, y: py },
                stub: Point {
                    x: px + into * (PITCH - 4),
                    y: py,
                },
                label: Point {
                    x: px + into * (PITCH + 6),
                    y: py,
                },
            };
        }
        self.base.point1 = self.pins[0].post;
        self.base.point2 = self.pins[b.post_count() - 1].post;
        self.base.x2 = x + b.width;
        self.base.y2 = y + b.height();
        self.set_bbox(x + 8, y, x + b.width - 8, y + b.height());
    }

    /// Drive pins always own their sources; the analyzer numbers them in
    /// post order, which for a fixed drive set is drive order.
    fn set_voltage_source(&mut self, j: usize, vs: i32) {
        if let Some(slot) = self.drive_vs.get_mut(j) {
            *slot = vs;
        }
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n1: usize) -> bool {
        self.board.drive_post.contains(&n1)
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        match self.board.drive_post.iter().position(|&p| p == n) {
            Some(i) => self.drive_current[i],
            None => 0.0,
        }
    }

    fn set_current(&mut self, vn: i32, c: f64) {
        for i in 0..N_DRIVE {
            if self.drive_vs[i] == vn {
                self.drive_current[i] = c;
            }
        }
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn stamp(&mut self, st: &mut State) {
        // Every drive pin: a voltage source from ground into the internal
        // node, marked as changing so the simplifier leaves the rows alone.
        let vs = self.drive_vs;
        let posts = self.board.post_count();
        for (i, &vs) in vs.iter().enumerate() {
            if vs < 0 {
                continue;
            }
            let post = self.board.drive_post[i];
            st.stamp_voltage_source_dynamic(0, self.base.nodes[posts + i], vs as usize);
            st.stamp_non_linear(self.base.nodes[posts + i]);
            st.stamp_non_linear(self.base.nodes[post]);
        }
        // A board with two RESET posts ties them together.
        if let Some(twin) = self.board.reset_twin {
            let reset = self.board.drive_post[N_DRIVE - 1];
            st.stamp_resistor(self.base.nodes[reset], self.base.nodes[twin], R_RESET_TWIN);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let board = self.board;
        for (i, &post) in board.drive_post.iter().enumerate() {
            let (v, r) = match DRIVE_IO.get(i) {
                Some(&(port, bit)) => {
                    let ddr = self.avr.pin_ddr(port) & (1 << bit) != 0;
                    // `pin_level` folds in a timer/counter compare output, so a
                    // sketch's analogWrite() reaches the wire as a square wave.
                    let high = self.avr.pin_level(port, bit);
                    if ddr {
                        (if high { HIGH_V } else { 0.0 }, R_DRIVE)
                    } else if high {
                        (HIGH_V, R_PULLUP) // input with the AVR pull-up enabled
                    } else {
                        (0.0, R_FLOAT)
                    }
                }
                None => (HIGH_V, R_RESET_PULLUP), // RESET: weak pull-up, always
            };
            let vs = self.drive_vs[i];
            if vs < 0 {
                continue;
            }
            let internal = self.base.nodes[board.post_count() + i];
            st.update_voltage_source(0, internal, vs as usize, v);
            st.stamp_resistor(internal, self.base.nodes[post], r);
        }
    }

    fn start_iteration(&mut self, st: &mut State) {
        // Every I/O pin's trace is published every step (for whoever watches
        // it), so a reader can wait for it rather than read the voltage.
        for &post in &self.board.drive_post[..N_DRIVE - 1] {
            st.pin_traces.announce(self.base.nodes[post]);
        }
    }

    fn runs_firmware(&self) -> bool {
        true
    }

    /// The core runs here rather than in `step_finished`: after every element
    /// has taken the step in, and with the parts that answer pins within
    /// reach.
    fn run_firmware(&mut self, st: &mut State, devices: &mut [&mut dyn PinDevice]) {
        // Where this step's pin traces start: before a reset below, so the
        // pins it releases are part of the span.
        let from = self.avr.cycle_stamp();
        // Sample the solver's pin voltages into the port input registers.
        let board = self.board;
        for (&(port, bit), &post) in DRIVE_IO.iter().zip(board.drive_post.iter()) {
            if self.post_volts(post) > THRESHOLD {
                let cur = self.avr.read_data(crate::avr::DATA_PIN[port]);
                self.avr.sync_pins(port, cur | (1 << bit));
            } else {
                let cur = self.avr.read_data(crate::avr::DATA_PIN[port]);
                self.avr.sync_pins(port, cur & !(1 << bit));
            }
        }
        // The ADC sees the same header pins as analog inputs: A0..A5 are
        // drive pins 14..19, a Nano's A6 and A7 are analog-only posts, and
        // AREF is passive. AVcc is the board's logic level.
        let mut adc = [0.0; 8];
        for (ch, i) in (14..N_DRIVE - 1).enumerate() {
            adc[ch] = self.post_volts(self.board.drive_post[i]);
        }
        for &(ch, post) in self.board.adc_only {
            adc[ch] = self.post_volts(post);
        }
        self.avr
            .set_adc_inputs(HIGH_V, self.post_volts(self.board.aref_post), adc);
        // The reset line: hold the core while it is driven below 1 V, and
        // re-arm it on the falling edge exactly as the chip's RESET does.
        let held = self.post_volts(self.board.drive_post[N_DRIVE - 1]) < 1.0;
        if held && !self.in_reset {
            self.avr.reset_cpu();
            self.in_reset = true;
        } else if !held {
            self.in_reset = false;
        }
        // The two-wire bus: hand the core a picture of who is wired to A4/A5
        // before it runs, and hand what it put on the wire back to those same
        // slaves afterwards. The core deals only in addresses and bytes — the
        // nodes stay here. [`crate::i2c`] explains why the protocol travels
        // this way instead of on SDA and SCL themselves.
        let sda = self.base.nodes[self.board.sda_post()];
        let scl = self.base.nodes[self.board.scl_post()];
        self.avr.set_twi_bus(st.i2c.snapshot(sda, scl));

        // The serial line on D0 (RxD): bytes a transmitter wired to it
        // posted since the last look, at this board's baud rate
        // ([`crate::uart`]). They join whatever the console typed.
        let baud = self.avr.usart_baud(F_CPU);
        let rxd = st
            .pin_traces
            .canonical(self.base.nodes[self.board.drive_post[0]]);
        let got = st.uart.receive(rxd, baud, &mut self.uart_cursor);
        self.framing_errors += got.framing_errors;
        if !got.bytes.is_empty() && self.avr.usart_receiving() {
            self.avr.serial_write_in(&got.bytes);
        }

        if self.firmware_loaded() && !held && self.cycles_per_step > 0 {
            self.run_core(st, devices);
        }

        let traffic = self.avr.take_twi_traffic();
        if !traffic.is_empty() {
            st.i2c.deliver(sda, scl, &traffic);
        }

        // What went out on D1 (TxD), for the receivers wired to it.
        let txd = st
            .pin_traces
            .canonical(self.base.nodes[self.board.drive_post[1]]);
        for byte in self.avr.take_sent() {
            st.uart.send(txd, byte, baud);
        }

        // Everything the pins did while the core ran, for whatever is wired
        // to them and cares about more than the level they were left at.
        let to = self.avr.cycle_stamp();
        self.publish_pin_traces(st, from, to);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        // Drive-pin currents arrive through `set_current` from the solved
        // source branch; passive pins carry nothing.
    }

    fn reset(&mut self) {
        self.avr.reset_cpu();
        // A simulation reset starts the traces over: every pin released.
        self.avr.take_pin_changes();
        self.pin_drive = [PinDrive::Released; N_DRIVE - 1];
        self.in_reset = false;
        for i in 0..N_DRIVE {
            self.drive_current[i] = 0.0;
            self.drive_curcount[i] = 0.0;
        }
        let n = self.base.volts.len();
        self.base.volts[..n].fill(0.0);
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let x = self.base.x;
        let y = self.base.y;
        let b = self.board;
        let (bw, bh) = (b.width, b.height());

        // The PCB.
        d.set_color(&crate::color::Color::rgb(0, 104, 138));
        d.fill_rect(x + 8, y, bw - 16, bh);
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        d.draw_rect(x + 8, y, bw - 16, bh);

        // Header stubs, current dots, posts and labels.
        let curcounts = self.drive_curcount;
        for (i, g) in self.pins.iter().enumerate() {
            let col = ctx.voltage_color(self.post_volts(i), hl);
            d.set_color(&col);
            crate::elm::draw_thick_line(d, g.stub, g.post);
            if let Some(di) = self.board.drive_post.iter().position(|&p| p == i) {
                let cur = self.drive_current[di];
                self.drive_curcount[di] = crate::elm::dot_count_add(cur, curcounts[di], ctx.s);
            }
            let white = ctx.s.white_color.clone();
            d.set_color(&white);
            crate::elm::draw_post(d, g.post, &white);
            d.set_font(9.0, false);
            let w = ctx.measure(b.labels[i], 9.0, false);
            let lx = g.label.x - (w / 2.0) as i32;
            d.draw_string(b.labels[i], lx, g.label.y + 3);
        }

        // Driven outputs get a marker at the board edge.
        for (&(port, bit), &post) in DRIVE_IO.iter().zip(b.drive_post.iter()) {
            let high = self.avr.pin_level(port, bit);
            let driven = self.avr.pin_ddr(port) & (1 << bit) != 0;
            if driven && high {
                let g = self.pins[post];
                d.set_color(&crate::color::Color::RED);
                d.fill_rect(g.post.x - 2, g.post.y - 2, 4, 4);
            }
        }

        // Board label and firmware status.
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(12.0, true);
        let w = ctx.measure(b.name, 12.0, true) as i32;
        d.draw_string(b.name, x + (bw - w) / 2, y + bh / 2 - 8);
        d.set_font(9.0, false);
        let status = if self.firmware_loaded() {
            format!("{} B firmware", self.image.len())
        } else {
            "no firmware".to_string()
        };
        let w = ctx.measure(&status, 9.0, false) as i32;
        d.draw_string(&status, x + (bw - w) / 2, y + bh / 2 + 8);
    }

    fn load_firmware_hex(&mut self, hex: &str) -> Result<(), String> {
        self.set_firmware_hex(hex)
    }

    fn take_serial(&mut self) -> Option<Vec<u8>> {
        Some(self.avr.take_serial())
    }

    fn serial_input(&mut self, bytes: &[u8]) {
        self.avr.serial_write_in(bytes);
    }

    fn eeprom(&self) -> Option<&[u8]> {
        Some(self.avr.eeprom())
    }

    fn firmware_info(&self) -> Option<String> {
        self.firmware_loaded().then(|| {
            format!(
                "{} bytes @ {:#06x}, {} cycles",
                self.image.len(),
                self.image_start,
                self.avr.cycles
            )
        })
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = self.board.name.to_string();
        arr[1] = if self.firmware_loaded() {
            format!(
                "firmware: {} bytes @ {:#06x}",
                self.image.len(),
                self.image_start
            )
        } else {
            "no firmware loaded".to_string()
        };
        arr[2] = format!("cycles: {}", self.avr.cycles);
        arr[3] = format!("PC {:#06x} SP {:#05x}", self.avr.pc, self.avr.sp());
        if self.framing_errors > 0 {
            arr[4] = format!(
                "serial: {} bytes at the wrong baud rate",
                self.framing_errors
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (the fifth family entry point)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[ARDUINO_UNO_DUMP_TYPE, ARDUINO_NANO_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["ArduinoUnoElm", "ArduinoNanoElm"];

/// Does this module build `tint`?
pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

/// Kind for a type code this module owns.
pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    BOARDS.iter().find(|b| b.dump_type == tint).map(|b| b.kind)
}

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
    let board = BOARDS.iter().find(|b| b.dump_type == tint)?;
    let e = ArduinoElm::undump_board(board, x1, y1, x2, y2, f, toks)?;
    Some(Box::new(e))
}

pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    _models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    let board = BOARDS.iter().find(|b| b.class_name == name)?;
    Some(Box::new(ArduinoElm::new_board(board, x1, y1)))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, ALL_KINDS};

    #[test]
    fn it_is_its_own_kind_and_not_a_java_chip() {
        let e = ArduinoElm::new(0, 0);
        assert_eq!(e.kind(), ElmKind::ArduinoUno);
        // There is no Arduino in the Java class hierarchy, so it must not
        // masquerade as a ChipElm (which would pull it into every
        // instanceof-driven special case).
        assert!(!is_a(ElmKind::ArduinoUno, ElmKind::ChipElm));
        assert!(is_a(ElmKind::ArduinoUno, ElmKind::CircuitElm));
        assert!(ALL_KINDS.contains(&ElmKind::ArduinoUno));
    }

    #[test]
    fn geometry_uses_the_whole_28_pin_layout() {
        let e = ArduinoElm::new(100, 64);
        assert_eq!(e.post_count(), 28);
        assert_eq!(e.internal_node_count(), 21);
        assert_eq!(e.voltage_source_count(), 21);
        // left column: D0 at (100, 80), D13 at (100, 288)
        assert_eq!((e.post(0).x, e.post(0).y), (100, 80));
        assert_eq!((e.post(13).x, e.post(13).y), (100, 288));
        // right column: AREF at 276, VIN (last post) at 276, row 13
        assert_eq!((e.post(14).x, e.post(14).y), (276, 80));
        assert_eq!((e.post(27).x, e.post(27).y), (276, 288));
        // D13 (drive 13) and RESET (drive 20) are wired; AREF is not.
        assert!(e.has_ground_connection(13));
        assert!(e.has_ground_connection(22));
        assert!(!e.has_ground_connection(14));
    }

    #[test]
    fn empty_board_dumps_and_reloads_as_a_fixed_point() {
        let e = ArduinoElm::new(32, 48);
        let line = e.dump();
        assert!(line.starts_with("217 32 48 208 288 0 80 0 -"), "{line}");
    }

    #[test]
    fn firmware_round_trips_through_the_dump() {
        let mut e = ArduinoElm::new(0, 0);
        let hex = crate::avr::b64_encode(&[0x0C, 0x94, 0x34, 0x00]);
        // build the image the way a loaded HEX file would leave it
        e.image = vec![0x0C, 0x94, 0x34, 0x00];
        e.image_start = 0;
        e.avr.load_program(&HexImage {
            start: 0,
            bytes: e.image.clone(),
        });
        let line = e.dump();
        assert!(line.ends_with(&format!(" {hex}")), "{line}");
        // undump path: split the line like the file parser would.
        let parts: Vec<&str> = line.splitn(7, ' ').collect();
        assert_eq!(parts.len(), 7, "{line}");
        let mut t = crate::parse::Tokens::new(parts[6]);
        let e2 = ArduinoElm::undump(0, 0, 0, 0, 0, &mut t).expect("undumps");
        assert_eq!(e2.image, e.image);
        assert_eq!(e2.dump(), line);
    }
}

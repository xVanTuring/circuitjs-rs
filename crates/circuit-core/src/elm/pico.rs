// SPDX-License-Identifier: GPL-2.0-or-later
//! The Raspberry Pi Pico: an RP2040 behind the board's two 20-pin headers.
//!
//! CircuitJS1 has no microcontroller element; this file and
//! [`crate::rp2040`] are original to this port. The pin-out is Raspberry
//! Pi's ("Raspberry Pi Pico Datasheet", §1 pin-out and §2.1: GP23 switches
//! the SMPS mode, GP24 senses VBUS, GP25 drives the on-board LED, GP29
//! reads VSYS/3 — none of them on a header). The element follows the Uno's
//! and the ESP32-C3's design (`elm/arduino.rs`, `elm/esp32c3.rs`):
//!
//! * Each of the 26 header GPIOs (GP0–GP22, GP26–GP28), and RUN, is a
//!   voltage source driving an internal node through a series resistor that
//!   follows what the pad does: 1 Ω driven, 50 kΩ for the chip's weak pull
//!   (the RP2040 datasheet's 50–80 kΩ, its lower end), 1e8 Ω released. RUN
//!   sits on the chip's own pull-up (about 50 kΩ, Pico datasheet §2.1).
//! * Logic is 3.3 V; a pad reads high above half of it.
//! * The chip advances once per accepted timestep in
//!   [`Elm::run_firmware`], by `ns_per_step` nanoseconds of firmware time
//!   (default 5000: real time against the default 5 µs step). The time is
//!   given in nanoseconds rather than clock cycles because the firmware sets
//!   its own clock (arduino-pico runs at 200 MHz, the SDK's default is 125).
//! * RUN below the threshold holds the chip in reset; letting go restarts it
//!   from power-on.
//! * The power pins (VBUS, VSYS, 3V3, 3V3_EN, ADC_VREF, GND, AGND) are
//!   passive, as on the other boards: the board does not power anything.
//! * The on-board LED on GP25 is drawn on the board; it is not in the
//!   circuit.
//!
//! The firmware travels in the circuit file as one base64 token holding the
//! packed flash image ([`crate::rp2040::uf2::pack`]).

use crate::avr::{b64_decode, b64_encode};
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, NodeRef, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_device::{PinDevice, Wiring};
use crate::pin_trace::{PinDrive, PinEdge, PinTrace};
use crate::rp2040::{uf2, PadDrive, Rp2040};
use crate::sim::State;

/// Reserved for the Pico board (241 and 242 are kept for its family).
pub const PICO_DUMP_TYPE: i32 = 240;
pub const CLASS_NAME: &str = "RaspberryPiPicoElm";

pub const POST_COUNT: usize = 40;
const ROWS: usize = 20;
const PITCH: i32 = 16;
const BOARD_W: i32 = 160;
const BOARD_H: i32 = PITCH * (ROWS as i32 + 1);

const HIGH_V: f64 = 3.3;
const THRESHOLD: f64 = HIGH_V / 2.0;
const R_DRIVE: f64 = 1.0;
const R_PULL: f64 = 50_000.0;
const R_RUN_PULLUP: f64 = 50_000.0;
const R_FLOAT: f64 = 1e8;

/// Real time at the default 5 µs maximum timestep.
pub const DEFAULT_NS_PER_STEP: i64 = 5_000;

/// Header pins 1..20 (left, top to bottom), then 40..21 (right, top to
/// bottom), as the board's silkscreen numbers them with the USB connector
/// at the top.
const PIN_LABELS: [&str; POST_COUNT] = [
    "GP0", "GP1", "GND", "GP2", "GP3", "GP4", "GP5", "GND", "GP6", "GP7", "GP8", "GP9", "GND",
    "GP10", "GP11", "GP12", "GP13", "GND", "GP14", "GP15", "VBUS", "VSYS", "GND", "3V3_EN", "3V3",
    "ADC_VREF", "GP28", "AGND", "GP27", "GP26", "RUN", "GP22", "GND", "GP21", "GP20", "GP19",
    "GP18", "GND", "GP17", "GP16",
];

/// The GPIO behind each header post, in drive order, and the post it is on.
const GPIO_POSTS: [(usize, usize); 26] = [
    (0, 0),
    (1, 1),
    (2, 3),
    (3, 4),
    (4, 5),
    (5, 6),
    (6, 8),
    (7, 9),
    (8, 10),
    (9, 11),
    (10, 13),
    (11, 14),
    (12, 15),
    (13, 16),
    (14, 18),
    (15, 19),
    (16, 39),
    (17, 38),
    (18, 36),
    (19, 35),
    (20, 34),
    (21, 33),
    (22, 31),
    (26, 29),
    (27, 28),
    (28, 26),
];
const RUN_POST: usize = 30;
/// Drives: the 26 GPIO posts, then RUN.
const N_DRIVE: usize = GPIO_POSTS.len() + 1;

/// The on-board LED.
const LED_GPIO: usize = 25;
/// Pin traces and the parts attending a run count nanoseconds of firmware
/// time: the chip stamps pin changes that way ([`crate::rp2040::PadChange`]),
/// so the stamps stay on one scale when the firmware changes `clk_sys`.
const TRACE_HZ: u64 = 1_000_000_000;
/// GP24 reads VBUS through a divider: high while USB powers the board.
const VBUS_SENSE_GPIO: usize = 24;
/// VSYS on USB power: 5 V less the Schottky diode's drop (Pico datasheet
/// §4.4, about 0.3 V).
const VSYS: f64 = 4.7;

#[derive(Clone, Copy)]
struct PinGeom {
    post: Point,
    stub: Point,
    label: Point,
}

fn pin_drive(d: PadDrive) -> PinDrive {
    match d {
        PadDrive::High => PinDrive::High,
        PadDrive::Low => PinDrive::Low,
        PadDrive::PullUp => PinDrive::PullUp,
        PadDrive::PullDown => PinDrive::PullDown,
        PadDrive::Released => PinDrive::Released,
    }
}

pub struct PicoElm {
    pub base: Base,
    pub chip: Rp2040,
    /// The flash image as uploaded; `dump` packs this, not the live flash,
    /// so it is the round-trip fixed point.
    pub flash: Vec<u8>,
    /// `flash` packed and base64-encoded, made once per upload.
    token: String,
    /// Why the flash does not boot, when it does not.
    pub boot_error: Option<String>,
    pub ns_per_step: i64,
    /// Firmware time, in nanoseconds, the chip is to have reached by the end
    /// of the current step: kept absolute so steps never drift.
    target_ns: u64,
    pins: Vec<PinGeom>,
    drive_vs: [i32; N_DRIVE],
    drive_current: [f64; N_DRIVE],
    drive_curcount: [f64; N_DRIVE],
    in_reset: bool,
    /// The levels last presented to the pads.
    levels: u32,
    /// What each header GPIO was doing when its trace last ended.
    pin_drive: [PinDrive; GPIO_POSTS.len()],
    /// Where each UART has read its RX line up to ([`crate::uart`]), and
    /// the frames that came at a baud rate it does not understand.
    uart_cursor: [u64; 2],
    framing_errors: u32,
}

impl PicoElm {
    fn blank(base: Base) -> Self {
        let mut e = PicoElm {
            base,
            chip: Rp2040::new(),
            flash: Vec::new(),
            token: "-".to_string(),
            boot_error: None,
            ns_per_step: DEFAULT_NS_PER_STEP,
            target_ns: 0,
            pins: vec![
                PinGeom {
                    post: Point { x: 0, y: 0 },
                    stub: Point { x: 0, y: 0 },
                    label: Point { x: 0, y: 0 },
                };
                POST_COUNT
            ],
            drive_vs: [-1; N_DRIVE],
            drive_current: [0.0; N_DRIVE],
            drive_curcount: [0.0; N_DRIVE],
            in_reset: false,
            levels: 0,
            pin_drive: [PinDrive::Released; GPIO_POSTS.len()],
            uart_cursor: [0; 2],
            framing_errors: 0,
        };
        e.base.no_diagonal = true;
        e.sync_pin_drive();
        e
    }

    pub fn new(x: i32, y: i32) -> Self {
        let mut e = Self::blank(Base::at(x, y));
        e.set_points();
        e.alloc_nodes();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let mut e = Self::blank(Base::at_points(x1, y1, x2, y2, f));
        if let Some(t) = toks.next_i32() {
            e.ns_per_step = i64::from(t).max(0);
        }
        if let Some(t) = toks.next() {
            if t != "-" {
                if let Some(flash) = b64_decode(&t).and_then(|p| uf2::unpack(&p)) {
                    e.flash = flash;
                    e.token = t;
                    e.power_on();
                }
            }
        }
        e.set_points();
        Some(e)
    }

    /// Start the chip from the stored flash, as power-on does.
    fn power_on(&mut self) {
        self.boot_error = None;
        if self.flash.is_empty() {
            return;
        }
        if let Err(e) = self.chip.load_flash(&self.flash) {
            self.boot_error = Some(e.to_string());
        }
        self.target_ns = self.chip.bus.nanos();
        self.chip.take_pad_changes();
        self.sync_pin_drive();
    }

    fn sync_pin_drive(&mut self) {
        for (k, &(gpio, _)) in GPIO_POSTS.iter().enumerate() {
            self.pin_drive[k] = pin_drive(self.chip.pad_drive(gpio));
        }
    }

    /// Make an uploaded file — a UF2 file or a raw flash image — the
    /// board's firmware, and start it.
    pub fn set_firmware(&mut self, bytes: &[u8]) -> Result<(), String> {
        let flash = uf2::flash_from_upload(bytes).map_err(|e| e.to_string())?;
        self.token = b64_encode(&uf2::pack(&flash));
        self.flash = flash;
        self.power_on();
        match &self.boot_error {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    pub fn firmware_loaded(&self) -> bool {
        !self.flash.is_empty() && self.boot_error.is_none()
    }

    fn post_volts(&self, p: usize) -> f64 {
        self.base.volts.get(p).copied().unwrap_or(0.0)
    }

    /// The circuit node behind GPIO `pad`, when a header post carries it.
    fn pad_node(&self, pad: usize) -> Option<NodeRef> {
        let &(_, post) = GPIO_POSTS.iter().find(|&&(gpio, _)| gpio == pad)?;
        self.base.nodes.get(post).copied()
    }

    /// Firmware seconds since power-on.
    fn seconds(&self) -> f64 {
        self.chip.bus.nanos() as f64 * 1e-9
    }

    /// Hand each watched header GPIO its trace from `from` to `to`.
    fn publish_pin_traces(&mut self, st: &mut State, from: u64, to: u64) {
        let changes = self.chip.take_pad_changes();
        let hz = TRACE_HZ;
        let watched: Vec<usize> = (0..GPIO_POSTS.len())
            .filter(|&k| st.pin_traces.watched(self.base.nodes[GPIO_POSTS[k].1]))
            .collect();
        let mut traces: Vec<PinTrace> = watched
            .iter()
            .map(|&k| PinTrace {
                from,
                to,
                hz,
                start: self.pin_drive[k],
                edges: Vec::new(),
            })
            .collect();
        for c in &changes {
            let Some(k) = GPIO_POSTS.iter().position(|&(g, _)| g == c.pad) else {
                continue;
            };
            let drive = pin_drive(c.drive);
            if drive == self.pin_drive[k] {
                continue;
            }
            self.pin_drive[k] = drive;
            if let Some(w) = watched.iter().position(|&x| x == k) {
                traces[w].edges.push(PinEdge {
                    cycle: c.tick.max(from),
                    drive,
                });
            }
        }
        for (trace, k) in traces.into_iter().zip(watched) {
            st.pin_traces
                .publish(self.base.nodes[GPIO_POSTS[k].1], trace);
        }
    }

    /// One step's worth of chip time, plain or attended by the parts that
    /// answer on the board's pins ([`crate::pin_device`]).
    fn run_chip(&mut self, st: &State, devices: &mut [&mut dyn PinDevice]) {
        self.target_ns += self.ns_per_step as u64;
        let target = self.target_ns;
        if target <= self.chip.bus.nanos() {
            return;
        }
        let board_nodes: Vec<NodeRef> = GPIO_POSTS
            .iter()
            .map(|&(_, post)| self.base.nodes[post])
            .collect();
        let Some(mut wiring) = Wiring::new(&board_nodes, devices, |n| st.pin_traces.canonical(n))
        else {
            self.chip.run_until_ns(target);
            return;
        };
        let pins = wiring.board_pins();
        let watch = pins.iter().fold(0u32, |m, &k| m | 1 << GPIO_POSTS[k].0);
        let settled = self.levels;
        let mut levels = self.levels;
        let mut first = true;
        // Parts see time in nanoseconds (pin changes are stamped so), which
        // stays one scale while the firmware changes clk_sys.
        let hz = TRACE_HZ;
        self.chip.run_attended(target, watch, |chip, changes| {
            let now = chip.bus.nanos();
            if std::mem::take(&mut first) {
                for &k in &pins {
                    let drive = pin_drive(chip.pad_drive(GPIO_POSTS[k].0));
                    wiring.board_drove(devices, k, drive, now, hz);
                }
            }
            for c in changes {
                if let Some(&k) = pins.iter().find(|&&k| GPIO_POSTS[k].0 == c.pad) {
                    wiring.board_drove(devices, k, pin_drive(c.drive), c.tick, hz);
                }
            }
            wiring.settle(devices, now, hz);
            let mut next = levels;
            for &k in &pins {
                let gpio = GPIO_POSTS[k].0;
                if wiring.level(devices, k, settled >> gpio & 1 != 0) {
                    next |= 1 << gpio;
                } else {
                    next &= !(1 << gpio);
                }
            }
            if next != levels {
                levels = next;
                chip.set_pad_levels(levels);
            }
            wiring.next_change(devices)
        });
        self.levels = levels;
    }

    fn drive_post(i: usize) -> usize {
        if i < GPIO_POSTS.len() {
            GPIO_POSTS[i].1
        } else {
            RUN_POST
        }
    }

    /// Whether the on-board LED is lit.
    pub fn led_on(&self) -> bool {
        self.chip.pad_drive(LED_GPIO) == PadDrive::High
    }
}

impl Elm for PicoElm {
    fn base(&self) -> &Base {
        &self.base
    }

    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }

    fn kind(&self) -> ElmKind {
        ElmKind::RaspberryPiPico
    }

    fn dump_type(&self) -> i32 {
        PICO_DUMP_TYPE
    }

    fn dump(&self) -> String {
        format!("{} {} {}", self.dump_base(), self.ns_per_step, self.token)
    }

    fn post_count(&self) -> usize {
        POST_COUNT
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
        for i in 0..POST_COUNT {
            let side = (i / ROWS) as i32;
            let row = (i % ROWS) as i32;
            let px = x + side * BOARD_W;
            let py = y + PITCH + row * PITCH;
            let into = if side == 0 { 1 } else { -1 };
            self.pins[i] = PinGeom {
                post: Point { x: px, y: py },
                stub: Point {
                    x: px + into * (PITCH - 4),
                    y: py,
                },
                label: Point {
                    x: px + into * (PITCH + 12),
                    y: py,
                },
            };
        }
        self.base.point1 = self.pins[0].post;
        self.base.point2 = self.pins[POST_COUNT - 1].post;
        self.base.x2 = x + BOARD_W;
        self.base.y2 = y + BOARD_H;
        self.set_bbox(x + 8, y, x + BOARD_W - 8, y + BOARD_H);
    }

    fn set_voltage_source(&mut self, j: usize, vs: i32) {
        if let Some(slot) = self.drive_vs.get_mut(j) {
            *slot = vs;
        }
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n1: usize) -> bool {
        (0..N_DRIVE).any(|i| Self::drive_post(i) == n1)
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        (0..N_DRIVE)
            .find(|&i| Self::drive_post(i) == n)
            .map_or(0.0, |i| self.drive_current[i])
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
        let vs = self.drive_vs;
        for (i, &vs) in vs.iter().enumerate() {
            if vs < 0 {
                continue;
            }
            st.stamp_voltage_source_dynamic(0, self.base.nodes[POST_COUNT + i], vs as usize);
            st.stamp_non_linear(self.base.nodes[POST_COUNT + i]);
            st.stamp_non_linear(self.base.nodes[Self::drive_post(i)]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let vss = self.drive_vs;
        for (i, &vs) in vss.iter().enumerate() {
            if vs < 0 {
                continue;
            }
            let (v, r) = match GPIO_POSTS.get(i) {
                Some(&(gpio, _)) => match self.chip.pad_drive(gpio) {
                    PadDrive::High => (HIGH_V, R_DRIVE),
                    PadDrive::Low => (0.0, R_DRIVE),
                    PadDrive::PullUp => (HIGH_V, R_PULL),
                    PadDrive::PullDown => (0.0, R_PULL),
                    PadDrive::Released => (0.0, R_FLOAT),
                },
                None => (HIGH_V, R_RUN_PULLUP),
            };
            let internal = self.base.nodes[POST_COUNT + i];
            st.update_voltage_source(0, internal, vs as usize, v);
            st.stamp_resistor(internal, self.base.nodes[Self::drive_post(i)], r);
        }
    }

    fn start_iteration(&mut self, st: &mut State) {
        for &(_, post) in &GPIO_POSTS {
            st.pin_traces.announce(self.base.nodes[post]);
        }
    }

    fn runs_firmware(&self) -> bool {
        true
    }

    fn run_firmware(&mut self, st: &mut State, devices: &mut [&mut dyn PinDevice]) {
        let from = self.chip.bus.nanos();
        // GP24 senses VBUS: the board is taken to be on USB power.
        let mut levels = 1u32 << VBUS_SENSE_GPIO;
        for &(gpio, post) in &GPIO_POSTS {
            if self.post_volts(post) > THRESHOLD {
                levels |= 1 << gpio;
            }
        }
        if levels != self.levels {
            self.levels = levels;
            self.chip.set_pad_levels(levels);
        }
        // Header pins wired to each other: an input reads a driving partner
        // inside the run (a jumper from MOSI to MISO, from one GPIO to
        // another), not a timestep later.
        let mut wired = [0u32; 30];
        for &(a, pa) in &GPIO_POSTS {
            for &(b, pb) in &GPIO_POSTS {
                let na = st.pin_traces.canonical(self.base.nodes[pa]);
                let nb = st.pin_traces.canonical(self.base.nodes[pb]);
                if a != b && na == nb {
                    wired[a] |= 1 << b;
                }
            }
        }
        self.chip.set_wired(wired);
        // GP26..GP28 are ADC0..2 on the header; ADC3 (GP29) reads VSYS/3.
        let adc = |p: usize| self.post_volts(p);
        self.chip
            .set_adc_volts([adc(29), adc(28), adc(26), VSYS / 3.0]);
        let held = self.post_volts(RUN_POST) < THRESHOLD;
        if held {
            self.in_reset = true;
        } else if self.in_reset {
            // Letting go of RUN restarts the chip; the flash keeps what the
            // firmware wrote to it (EEPROM, LittleFS), as on the board.
            self.in_reset = false;
            if self.firmware_loaded() {
                if let Err(e) = self.chip.power_on() {
                    self.boot_error = Some(e.to_string());
                }
                self.target_ns = self.chip.bus.nanos();
                self.chip.take_pad_changes();
                self.sync_pin_drive();
            }
            self.chip.set_pad_levels(self.levels);
        }
        // The two-wire buses, as the other boards do it: a picture of what is
        // wired to each controller's pins before the chip runs, its traffic
        // to those same devices afterwards. Until the sketch gives I2C0 its
        // pins, arduino-pico's Wire defaults (SDA GP4, SCL GP5) are assumed,
        // and Wire1's (GP26, GP27) for I2C1, so a Wire.begin() and a first
        // transfer inside one step still find the bus.
        let mut buses = [None, None];
        for (n, default) in [(4, 5), (26, 27)].into_iter().enumerate() {
            let (sda, scl) = self.chip.i2c_pads(n).unwrap_or(default);
            buses[n] = self.pad_node(sda).zip(self.pad_node(scl));
            if let Some((sda, scl)) = buses[n] {
                self.chip.set_i2c_bus(n, st.i2c.snapshot(sda, scl));
            }
        }
        // Serial lines ([`crate::uart`]): each UART hears the line its RX pin
        // is wired to, and puts what it sent on the line its TX pin is on.
        for n in 0..2 {
            let (_, rx) = self.chip.uart_pads(n);
            let Some(node) = rx.and_then(|p| self.pad_node(p)) else {
                continue;
            };
            let node = st.pin_traces.canonical(node);
            let baud = self.chip.uart_baud(n);
            let got = st.uart.receive(node, baud, &mut self.uart_cursor[n]);
            self.framing_errors += got.framing_errors;
            if !got.bytes.is_empty() {
                self.chip.line_in(n, &got.bytes);
            }
        }
        if self.firmware_loaded() && !held && self.ns_per_step > 0 {
            self.run_chip(st, devices);
        } else {
            // Held or empty: firmware time does not pass, and the next run
            // starts from where the chip stands.
            self.target_ns = self.chip.bus.nanos();
        }
        for (n, bus) in buses.into_iter().enumerate() {
            let traffic = self.chip.take_i2c_traffic(n);
            if let Some((sda, scl)) = bus {
                st.i2c.deliver(sda, scl, &traffic);
            }
        }
        for n in 0..2 {
            let sent = self.chip.take_line_out(n);
            let (tx, _) = self.chip.uart_pads(n);
            let Some(node) = tx.and_then(|p| self.pad_node(p)) else {
                continue;
            };
            let node = st.pin_traces.canonical(node);
            let baud = self.chip.uart_baud(n);
            for byte in sent {
                st.uart.send(node, byte, baud);
            }
        }
        let to = self.chip.bus.nanos();
        self.publish_pin_traces(st, from, to);
    }

    fn calculate_current(&mut self, _st: &mut State) {}

    fn reset(&mut self) {
        self.power_on();
        self.in_reset = false;
        self.levels = 0;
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

        // The green PCB, the USB connector at the top, the RP2040.
        d.set_color(&crate::color::Color::rgb(24, 110, 60));
        d.fill_rect(x + 8, y, BOARD_W - 16, BOARD_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + 8, y, BOARD_W - 16, BOARD_H);
        d.set_color(&crate::color::Color::rgb(190, 192, 196));
        d.fill_rect(x + BOARD_W / 2 - 16, y - 4, 32, 18);
        d.set_color(&crate::color::Color::rgb(30, 30, 32));
        d.fill_rect(x + BOARD_W / 2 - 24, y + 120, 48, 48);

        let curcounts = self.drive_curcount;
        for (i, g) in self.pins.iter().enumerate() {
            let col = ctx.voltage_color(self.post_volts(i), hl);
            d.set_color(&col);
            crate::elm::draw_thick_line(d, g.stub, g.post);
            if let Some(di) = (0..N_DRIVE).find(|&k| Self::drive_post(k) == i) {
                let cur = self.drive_current[di];
                self.drive_curcount[di] = crate::elm::dot_count_add(cur, curcounts[di], ctx.s);
            }
            let white = ctx.s.white_color.clone();
            d.set_color(&white);
            crate::elm::draw_post(d, g.post, &white);
            d.set_font(8.0, false);
            let w = ctx.measure(PIN_LABELS[i], 8.0, false);
            let lx = g.label.x - (w / 2.0) as i32;
            d.draw_string(PIN_LABELS[i], lx, g.label.y + 3);
        }

        // Outputs driven high get a marker at the header.
        for &(gpio, post) in &GPIO_POSTS {
            if self.chip.pad_drive(gpio) == PadDrive::High {
                let g = self.pins[post];
                d.set_color(&crate::color::Color::RED);
                d.fill_rect(g.post.x - 2, g.post.y - 2, 4, 4);
            }
        }

        // The on-board LED (GP25), beside the USB connector.
        let led = if self.led_on() {
            crate::color::Color::rgb(80, 255, 80)
        } else {
            crate::color::Color::rgb(40, 60, 40)
        };
        d.set_color(&led);
        d.fill_rect(x + BOARD_W / 2 - 34, y + 22, 8, 8);
        d.set_color(&ctx.s.light_gray_color.clone());
        d.draw_rect(x + BOARD_W / 2 - 34, y + 22, 8, 8);

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(10.0, true);
        let title = "Pico";
        let w = ctx.measure(title, 10.0, true);
        d.draw_string(title, x + BOARD_W / 2 - (w / 2.0) as i32, y + 146);
        d.set_font(8.0, false);
        let status = match (&self.boot_error, self.flash.is_empty()) {
            (Some(_), _) => "does not boot".to_string(),
            (None, true) => "no firmware".to_string(),
            (None, false) => format!("{} KiB", self.token.len() * 3 / 4 / 1024),
        };
        let w = ctx.measure(&status, 8.0, false);
        d.draw_string(&status, x + BOARD_W / 2 - (w / 2.0) as i32, y + 200);
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        // Firmware time per timestep, in microseconds. 5 keeps the chip in
        // step with the circuit at the default 5 µs; firmware that waits a
        // lot (`delay`, a slow bus) wants far more.
        (n == 0).then(|| {
            EditInfo::text(
                "Firmware time per timestep (µs)",
                self.ns_per_step as f64 / 1000.0,
            )
            .with_dimensionless(true)
            .with_no_sliders(true)
        })
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 && ei.value.is_finite() {
            // A second of firmware per step at most.
            self.ns_per_step = ((ei.value * 1000.0).round() as i64).clamp(0, 1_000_000_000);
        }
    }

    fn load_firmware_bin(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.set_firmware(bytes)
    }

    fn load_firmware_hex(&mut self, _hex: &str) -> Result<(), String> {
        Err("the Raspberry Pi Pico takes a .uf2 (or .bin) file, not Intel HEX".to_string())
    }

    fn take_serial(&mut self) -> Option<Vec<u8>> {
        Some(self.chip.take_console())
    }

    fn serial_input(&mut self, bytes: &[u8]) {
        self.chip.console_input(bytes);
    }

    fn firmware_info(&self) -> Option<String> {
        self.firmware_loaded().then(|| {
            format!(
                "{} KiB flash, {:.3} s run, {} MHz",
                self.flash.len() / 1024,
                self.seconds(),
                self.chip.clk_sys_hz() / 1_000_000
            )
        })
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "Raspberry Pi Pico".to_string();
        arr[1] = match (&self.boot_error, self.flash.is_empty()) {
            (Some(e), _) => format!("firmware does not boot: {e}"),
            (None, true) => "no firmware loaded".to_string(),
            (None, false) => format!("{} KiB flash image", self.flash.len() / 1024),
        };
        arr[2] = format!("time: {:.6} s", self.seconds());
        arr[3] = match self.chip.halt() {
            Some(h) => format!("halted: {h}"),
            None => format!("PC {:#010x}", self.chip.core.pc()),
        };
        arr[4] = format!(
            "clk_sys {} MHz, LED {}",
            self.chip.clk_sys_hz() / 1_000_000,
            if self.led_on() { "on" } else { "off" }
        );
        if self.framing_errors > 0 && arr.len() > 5 {
            arr[5] = format!(
                "serial: {} bytes at the wrong baud rate",
                self.framing_errors
            );
        }
    }
}

pub const OWNED_TYPES: &[i32] = &[PICO_DUMP_TYPE];
pub const OWNED_CLASSES: &[&str] = &[CLASS_NAME];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    (tint == PICO_DUMP_TYPE).then_some(ElmKind::RaspberryPiPico)
}

#[allow(clippy::too_many_arguments)] // the family entry point's shape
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
    if tint != PICO_DUMP_TYPE {
        return None;
    }
    Some(Box::new(PicoElm::undump(x1, y1, x2, y2, f, toks)?))
}

pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    _models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    (name == CLASS_NAME).then(|| Box::new(PicoElm::new(x1, y1)) as Box<dyn Elm>)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, ALL_KINDS};

    #[test]
    fn it_is_its_own_kind() {
        let e = PicoElm::new(0, 0);
        assert_eq!(e.kind(), ElmKind::RaspberryPiPico);
        assert!(!is_a(ElmKind::RaspberryPiPico, ElmKind::ChipElm));
        assert!(ALL_KINDS.contains(&ElmKind::RaspberryPiPico));
    }

    #[test]
    fn the_headers_follow_the_silkscreen() {
        let e = PicoElm::new(96, 64);
        assert_eq!(e.post_count(), 40);
        // Pin 1 (GP0) top left, pin 20 (GP15) bottom left.
        assert_eq!((e.post(0).x, e.post(0).y), (96, 80));
        assert_eq!((e.post(19).x, e.post(19).y), (96, 80 + 19 * 16));
        // Pin 40 (VBUS) top right, pin 21 (GP16) bottom right.
        assert_eq!(PIN_LABELS[20], "VBUS");
        assert_eq!((e.post(20).x, e.post(20).y), (256, 80));
        assert_eq!(PIN_LABELS[39], "GP16");
        // Every GPIO post names its GPIO, and every GPnn label has a drive.
        for &(gpio, post) in &GPIO_POSTS {
            assert_eq!(PIN_LABELS[post], format!("GP{gpio}"));
        }
        let gp_labels = PIN_LABELS.iter().filter(|l| l.starts_with("GP")).count();
        assert_eq!(gp_labels, GPIO_POSTS.len());
        assert_eq!(PIN_LABELS[RUN_POST], "RUN");
        assert!(e.has_ground_connection(RUN_POST));
        assert!(e.has_ground_connection(39), "GP16 is driven");
        assert!(!e.has_ground_connection(24), "3V3 is passive");
    }

    #[test]
    fn firmware_time_per_step_is_editable_and_saved() {
        let mut e = PicoElm::new(0, 0);
        let mut st = State::default();
        let mut row = e.edit_info(0).expect("one row");
        assert_eq!(row.value, 5.0);
        assert!(e.edit_info(1).is_none());
        row.value = 4000.0;
        e.set_edit_value(0, &row, &mut st);
        assert!(
            e.dump().starts_with("240 0 0 160 336 0 4000000 -"),
            "{}",
            e.dump()
        );
        row.value = -5.0;
        e.set_edit_value(0, &row, &mut st);
        assert_eq!(e.ns_per_step, 0);
    }

    #[test]
    fn an_empty_board_dumps_as_a_fixed_point() {
        let e = PicoElm::new(32, 48);
        let line = e.dump();
        assert!(line.starts_with("240 32 48 192 384 0 5000 -"), "{line}");
        let parts: Vec<&str> = line.splitn(7, ' ').collect();
        let mut t = Tokens::new(parts[6]);
        let e2 = PicoElm::undump(32, 48, 192, 384, 0, &mut t).unwrap();
        assert_eq!(e2.dump(), line);
    }

    #[test]
    fn refuses_hex_and_garbage() {
        let mut e = PicoElm::new(0, 0);
        assert!(e.load_firmware_hex(":00000001FF").is_err());
        assert!(e.load_firmware_bin(b"nonsense").is_err(), "no valid boot2");
        assert!(!e.firmware_loaded());
    }
}

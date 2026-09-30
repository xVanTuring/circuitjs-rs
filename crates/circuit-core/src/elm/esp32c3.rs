// SPDX-License-Identifier: GPL-2.0-or-later
//! The ESP32-C3-DevKitM-1: an ESP32-C3 behind the board's two 15-pin headers.
//!
//! CircuitJS1 has no microcontroller element; this file and
//! [`crate::esp32c3`] are original to this port. The pin-out is Espressif's
//! (the "ESP32-C3-DevKitM-1 User Guide", header blocks J1 and J3), and the
//! element follows the Arduino Uno's design (`elm/arduino.rs`):
//!
//! * Every GPIO on a header, and RST, is a voltage source driving an internal
//!   node through a series resistor whose value follows what the pad does:
//!   1 Ω driven, 45 kΩ for the chip's weak pull-up or pull-down (the
//!   datasheet's typical internal pull), 1e8 Ω released. RST sits on the
//!   board's 10 kΩ pull-up.
//! * Logic is 3.3 V; a pad reads high above half of it. IO0–IO5 also hand
//!   their voltage to the ADC at the end of every step.
//! * `analogWrite`/`ledcWrite` PWM reaches a pad edge by edge, but the
//!   circuit sees a pad's level only where a step ends (and elements that
//!   read pin traces see every edge).
//! * The chip advances once per accepted timestep in
//!   [`Elm::step_finished`], `ticks_per_step` 160 MHz clock periods at a
//!   time: 800 is real time against the default 5 µs step.
//! * RST below the threshold holds the chip; letting go restarts it from
//!   power-on, as CHIP_PU does.
//! * The power pins (3V3, 5V, GND) are passive, as on the Uno: the board
//!   does not power anything.
//! * UART0 (the TX/RX pins) is the serial console, at the byte level: its
//!   bytes go to the host, not onto the TX pin as a waveform. A sketch built
//!   with "USB CDC On Boot" opens `Serial` on the chip's own USB Serial/JTAG
//!   port instead, and from then on the console is that port, as on boards
//!   whose USB connector is the chip's (the DevKitM-1's is the USB-to-UART
//!   bridge's).
//! * The I²C controller talks to the devices wired to its SDA and SCL pads
//!   through the circuit's transaction-level bus ([`crate::i2c`]), as the
//!   Uno's TWI does; the two pads themselves stay at their pull-ups.
//! * The board's WS2812 RGB LED on GPIO8 (the Arduino core's `LED_BUILTIN`
//!   and `RGB_BUILTIN`) decodes the pad's own pulses, whatever drives them,
//!   and is drawn in the colour it latched, lifted so that the dim values
//!   sketches use still show; it is not in the circuit and draws no current.
//!
//! The firmware travels in the circuit file as one base64 token holding the
//! packed flash image ([`crate::esp32c3::firmware::pack`]).

use crate::avr::{b64_decode, b64_encode};
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::neopixel::{shown_colour, Ws2812Chain};
use crate::elm::{Base, EditInfo, Elm, ElmKind, NodeRef, Point};
use crate::esp32c3::{firmware, Esp32c3, PadDrive, DEFAULT_FLASH_SIZE, TICKS_PER_SECOND};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_device::{PinDevice, Wiring};
use crate::pin_trace::{PinDrive, PinEdge, PinTrace};
use crate::sim::State;

/// The first type code after the Uno's family (217–225).
pub const ESP32C3_DEVKIT_DUMP_TYPE: i32 = 231;
pub const CLASS_NAME: &str = "Esp32c3DevKitElm";
/// Next free after the WS2812 strip (232).
pub const ESP32C3_SUPER_MINI_DUMP_TYPE: i32 = 233;
pub const SUPER_MINI_CLASS_NAME: &str = "Esp32c3SuperMiniElm";

const PITCH: i32 = 16;

/// What the board has on GPIO8 besides the header pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnboardLed {
    /// A WS2812, decoded from the pad's pulses.
    Rgb,
    /// A plain LED from 3V3 through a resistor to the pad: lit while the pad
    /// drives low.
    ActiveLow,
}

/// The GPIO the on-board LED hangs on, on both boards.
const LED_GPIO: usize = 8;

/// What sets one ESP32-C3 board apart from another: the header and what is
/// on the board. The chip and everything behind the pads are the same.
pub struct Board {
    pub dump_type: i32,
    pub class_name: &'static str,
    pub kind: ElmKind,
    pub name: &'static str,
    /// Posts down each side; the left column is posts `0..rows`, the right
    /// column the rest, both from the top.
    rows: usize,
    width: i32,
    labels: &'static [&'static str],
    /// The GPIO behind each header post, in drive order, and the post.
    gpio_posts: &'static [(usize, usize)],
    /// The post RST (CHIP_PU) is on, when the header has one.
    rst_post: Option<usize>,
    led: OnboardLed,
    /// Where the module's metal can is drawn, as (left, top, width, height)
    /// from the anchor, and the heights of the title, the LED and the
    /// firmware status.
    can: (i32, i32, i32, i32),
    title_y: i32,
    led_y: i32,
    status_y: i32,
}

impl Board {
    fn height(&self) -> i32 {
        PITCH * (self.rows as i32 + 1)
    }

    fn post_count(&self) -> usize {
        self.labels.len()
    }

    /// Drives: the GPIO posts, then RST if there is one.
    fn drive_count(&self) -> usize {
        self.gpio_posts.len() + usize::from(self.rst_post.is_some())
    }
}

/// Espressif's ESP32-C3-DevKitM-1: J1 (left, top to bottom) then J3 (right,
/// top to bottom), per the board's user guide; a WS2812 on GPIO8.
pub static DEVKITM1: Board = Board {
    dump_type: ESP32C3_DEVKIT_DUMP_TYPE,
    class_name: CLASS_NAME,
    kind: ElmKind::Esp32c3DevKit,
    name: "ESP32-C3-DevKitM-1",
    rows: 15,
    width: 144,
    labels: &[
        "GND", "3V3", "3V3", "IO2", "IO3", "GND", "RST", "GND", "IO0", "IO1", "IO10", "GND", "5V",
        "5V", "GND", "GND", "TX", "RX", "GND", "IO9", "IO8", "GND", "IO7", "IO6", "IO5", "IO4",
        "GND", "IO18", "IO19", "GND",
    ],
    gpio_posts: &[
        (2, 3),
        (3, 4),
        (0, 8),
        (1, 9),
        (10, 10),
        (21, 16),
        (20, 17),
        (9, 19),
        (8, 20),
        (7, 22),
        (6, 23),
        (5, 24),
        (4, 25),
        (18, 27),
        (19, 28),
    ],
    rst_post: Some(6),
    led: OnboardLed::Rgb,
    can: (40, 20, 64, 72),
    title_y: 60,
    led_y: 108,
    status_y: 152,
};

/// The widely sold "ESP32-C3 Super Mini": eight pins a side, USB on top
/// (5V, GND, 3V3, GPIO4..GPIO0 down the left; GPIO5..GPIO10, GPIO20 (RX),
/// GPIO21 (TX) down the right), no RST pin, and a blue LED on GPIO8 that
/// lights when the pin goes low. Its only USB port is the chip's own, so
/// sketches for it are usually built with "USB CDC On Boot".
pub static SUPER_MINI: Board = Board {
    dump_type: ESP32C3_SUPER_MINI_DUMP_TYPE,
    class_name: SUPER_MINI_CLASS_NAME,
    kind: ElmKind::Esp32c3SuperMini,
    name: "ESP32-C3 Super Mini",
    rows: 8,
    width: 112,
    labels: &[
        "5V", "GND", "3V3", "IO4", "IO3", "IO2", "IO1", "IO0", "IO5", "IO6", "IO7", "IO8", "IO9",
        "IO10", "RX", "TX",
    ],
    gpio_posts: &[
        (4, 3),
        (3, 4),
        (2, 5),
        (1, 6),
        (0, 7),
        (5, 8),
        (6, 9),
        (7, 10),
        (8, 11),
        (9, 12),
        (10, 13),
        (20, 14),
        (21, 15),
    ],
    rst_post: None,
    led: OnboardLed::ActiveLow,
    can: (32, 20, 48, 40),
    title_y: 76,
    led_y: 96,
    status_y: 128,
};

const HIGH_V: f64 = 3.3;
const THRESHOLD: f64 = HIGH_V / 2.0;
const R_DRIVE: f64 = 1.0;
const R_PULL: f64 = 45_000.0;
const R_RST_PULLUP: f64 = 10_000.0;
const R_FLOAT: f64 = 1e8;

/// Real time at the default 5 µs maximum timestep.
pub const DEFAULT_TICKS_PER_STEP: i64 = 800;

/// The DevKitM-1's addressable RGB LED: a chain of one WS2812, decoded as
/// the strip element decodes its data line.
fn rgb_led() -> Ws2812Chain {
    Ws2812Chain::new(1)
}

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

pub struct Esp32c3Elm {
    pub base: Base,
    /// Which board this is.
    board: &'static Board,
    pub soc: Esp32c3,
    /// The flash image as uploaded; `dump` packs this, not the live flash, so
    /// it is the round-trip fixed point.
    pub flash: Vec<u8>,
    /// `flash` packed and base64-encoded, made once per upload: saving,
    /// undo snapshots and the clipboard all dump the element.
    token: String,
    /// Why the flash does not boot, when it does not.
    pub boot_error: Option<String>,
    pub ticks_per_step: i64,
    pins: Vec<PinGeom>,
    drive_vs: Vec<i32>,
    drive_current: Vec<f64>,
    drive_curcount: Vec<f64>,
    in_reset: bool,
    /// The levels last presented to the pads.
    levels: u32,
    /// What each header GPIO was doing when its trace last ended.
    pin_drive: Vec<PinDrive>,
    /// The DevKitM-1's RGB LED on GPIO8 (unused on a board without one).
    pub rgb_led: Ws2812Chain,
    /// Where each UART has read its RX line up to ([`crate::uart`]), and
    /// the frames that came at a baud rate it does not understand.
    uart_cursor: [u64; 2],
    framing_errors: u32,
}

impl Esp32c3Elm {
    fn blank(board: &'static Board, base: Base) -> Self {
        let drives = board.drive_count();
        let mut e = Esp32c3Elm {
            base,
            board,
            soc: Esp32c3::new(),
            flash: Vec::new(),
            token: "-".to_string(),
            boot_error: None,
            ticks_per_step: DEFAULT_TICKS_PER_STEP,
            pins: vec![
                PinGeom {
                    post: Point { x: 0, y: 0 },
                    stub: Point { x: 0, y: 0 },
                    label: Point { x: 0, y: 0 },
                };
                board.post_count()
            ],
            drive_vs: vec![-1; drives],
            drive_current: vec![0.0; drives],
            drive_curcount: vec![0.0; drives],
            in_reset: false,
            levels: 0,
            pin_drive: vec![PinDrive::Released; board.gpio_posts.len()],
            uart_cursor: [0; 2],
            framing_errors: 0,
            rgb_led: rgb_led(),
        };
        e.base.no_diagonal = true;
        e.sync_pin_drive();
        e
    }

    /// A DevKitM-1 anchored at (`x`, `y`).
    pub fn new(x: i32, y: i32) -> Self {
        Self::new_board(&DEVKITM1, x, y)
    }

    pub fn new_board(board: &'static Board, x: i32, y: i32) -> Self {
        let mut e = Self::blank(board, Base::at(x, y));
        e.set_points();
        e.alloc_nodes();
        e
    }

    /// A DevKitM-1 from its dump line.
    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        Self::undump_board(&DEVKITM1, x1, y1, x2, y2, f, toks)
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
        if let Some(t) = toks.next_i32() {
            e.ticks_per_step = i64::from(t).max(0);
        }
        if let Some(t) = toks.next() {
            if t != "-" {
                if let Some(flash) = b64_decode(&t).and_then(|p| firmware::unpack(&p)) {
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
        let mut flash = self.flash.clone();
        if flash.len() < DEFAULT_FLASH_SIZE {
            flash.resize(DEFAULT_FLASH_SIZE, crate::esp32c3::ERASED);
        }
        if let Err(e) = self.soc.load_flash(&flash) {
            self.boot_error = Some(e.to_string());
        }
        self.soc.take_pad_changes();
        self.sync_pin_drive();
    }

    fn sync_pin_drive(&mut self) {
        for (k, &(gpio, _)) in self.board.gpio_posts.iter().enumerate() {
            self.pin_drive[k] = pin_drive(self.soc.pad_drive(gpio));
        }
    }

    /// Make an uploaded file — a merged flash image or an application image —
    /// the board's firmware, and start it.
    pub fn set_firmware_bin(&mut self, bytes: &[u8]) -> Result<(), String> {
        let flash = firmware::flash_from_upload(bytes).map_err(|e| e.to_string())?;
        self.token = b64_encode(&firmware::pack(&flash));
        self.flash = flash;
        self.power_on();
        self.rgb_led = rgb_led();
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

    /// The circuit node behind GPIO`pad`, when a header post carries it.
    fn pad_node(&self, pad: usize) -> Option<crate::elm::NodeRef> {
        let &(_, post) = self
            .board
            .gpio_posts
            .iter()
            .find(|&&(gpio, _)| gpio == pad)?;
        self.base.nodes.get(post).copied()
    }

    /// Hand each watched header GPIO its trace from `from` to `to`.
    fn publish_pin_traces(&mut self, st: &mut State, from: u64, to: u64) {
        let changes = self.soc.take_pad_changes();
        let gpio_posts = self.board.gpio_posts;
        let rgb = self.board.led == OnboardLed::Rgb;
        let watched: Vec<usize> = (0..gpio_posts.len())
            .filter(|&k| st.pin_traces.watched(self.base.nodes[gpio_posts[k].1]))
            .collect();
        let mut traces: Vec<PinTrace> = watched
            .iter()
            .map(|&k| PinTrace {
                from,
                to,
                hz: TICKS_PER_SECOND,
                start: self.pin_drive[k],
                edges: Vec::new(),
            })
            .collect();
        for c in &changes {
            if rgb && c.pad == LED_GPIO {
                self.rgb_led
                    .edge(c.tick, c.drive == PadDrive::High, TICKS_PER_SECOND);
            }
            let Some(k) = gpio_posts.iter().position(|&(g, _)| g == c.pad) else {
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
        if rgb {
            self.rgb_led.settle(to, TICKS_PER_SECOND);
        }
        for (trace, k) in traces.into_iter().zip(watched) {
            st.pin_traces
                .publish(self.base.nodes[gpio_posts[k].1], trace);
        }
    }

    /// One step's worth of chip time. With no part answering on the board's
    /// pads that is a plain run; otherwise the chip runs attended
    /// ([`crate::pin_device`]), as the Uno's core does: every change to a pad
    /// a part is on goes to the parts on it, the chip stops when a part has
    /// an output change of its own coming, and after either the pads are
    /// shown what is on the wire.
    fn run_chip(&mut self, st: &State, devices: &mut [&mut dyn PinDevice]) {
        let ticks = self.ticks_per_step as u64;
        let gpio_posts = self.board.gpio_posts;
        let board_nodes: Vec<NodeRef> = gpio_posts
            .iter()
            .map(|&(_, post)| self.base.nodes[post])
            .collect();
        let Some(mut wiring) = Wiring::new(&board_nodes, devices, |n| st.pin_traces.canonical(n))
        else {
            self.soc.run(ticks);
            return;
        };

        // Board pins are indices into the board's GPIO posts.
        let pins = wiring.board_pins();
        let watch = pins.iter().fold(0u32, |m, &k| m | 1 << gpio_posts[k].0);
        let settled = self.levels;
        let mut levels = self.levels;
        let mut first = true;
        self.soc.run_attended(ticks, watch, |soc, changes| {
            let now = soc.bus.now;
            // What the program did to the pads parts are on, in order; when
            // the run begins, where each of them stands.
            if std::mem::take(&mut first) {
                for &k in &pins {
                    let drive = pin_drive(soc.pad_drive(gpio_posts[k].0));
                    wiring.board_drove(devices, k, drive, now, TICKS_PER_SECOND);
                }
            }
            for c in changes {
                if let Some(&k) = pins.iter().find(|&&k| gpio_posts[k].0 == c.pad) {
                    wiring.board_drove(devices, k, pin_drive(c.drive), c.tick, TICKS_PER_SECOND);
                }
            }
            wiring.settle(devices, now, TICKS_PER_SECOND);
            // What is on the wire now.
            let mut next = levels;
            for &k in &pins {
                let gpio = gpio_posts[k].0;
                if wiring.level(devices, k, settled >> gpio & 1 != 0) {
                    next |= 1 << gpio;
                } else {
                    next &= !(1 << gpio);
                }
            }
            if next != levels {
                levels = next;
                soc.set_pad_levels(levels);
            }
            wiring.next_change(devices)
        });
        self.levels = levels;
    }

    /// The header post drive `i` is on: a GPIO's, or RST's after them.
    fn drive_post(&self, i: usize) -> usize {
        match self.board.gpio_posts.get(i) {
            Some(&(_, post)) => post,
            None => self.board.rst_post.unwrap_or(0),
        }
    }

    fn drive_count(&self) -> usize {
        self.board.drive_count()
    }

    /// Whether an active-low on-board LED is lit: its pad drives low.
    pub fn plain_led_lit(&self) -> bool {
        self.board.led == OnboardLed::ActiveLow && self.soc.pad_drive(LED_GPIO) == PadDrive::Low
    }
}

impl Elm for Esp32c3Elm {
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
        format!(
            "{} {} {}",
            self.dump_base(),
            self.ticks_per_step,
            self.token
        )
    }

    fn post_count(&self) -> usize {
        self.board.post_count()
    }

    fn internal_node_count(&self) -> usize {
        self.drive_count()
    }

    fn voltage_source_count(&self) -> usize {
        self.drive_count()
    }

    fn post(&self, n: usize) -> Point {
        self.pins.get(n).map(|p| p.post).unwrap_or(self.base.point1)
    }

    fn set_points(&mut self) {
        let x = self.base.x;
        let y = self.base.y;
        let b = self.board;
        for i in 0..b.post_count() {
            let side = (i / b.rows) as i32;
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
                    x: px + into * (PITCH + 8),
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

    fn set_voltage_source(&mut self, j: usize, vs: i32) {
        if let Some(slot) = self.drive_vs.get_mut(j) {
            *slot = vs;
        }
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n1: usize) -> bool {
        (0..self.drive_count()).any(|i| self.drive_post(i) == n1)
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        (0..self.drive_count())
            .find(|&i| self.drive_post(i) == n)
            .map_or(0.0, |i| self.drive_current[i])
    }

    fn set_current(&mut self, vn: i32, c: f64) {
        for i in 0..self.drive_count() {
            if self.drive_vs[i] == vn {
                self.drive_current[i] = c;
            }
        }
    }

    fn non_linear(&self) -> bool {
        true
    }

    fn stamp(&mut self, st: &mut State) {
        let posts = self.board.post_count();
        for (i, &vs) in self.drive_vs.iter().enumerate() {
            if vs < 0 {
                continue;
            }
            st.stamp_voltage_source_dynamic(0, self.base.nodes[posts + i], vs as usize);
            st.stamp_non_linear(self.base.nodes[posts + i]);
            st.stamp_non_linear(self.base.nodes[self.drive_post(i)]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        let posts = self.board.post_count();
        for (i, &vs) in self.drive_vs.iter().enumerate() {
            if vs < 0 {
                continue;
            }
            let (v, r) = match self.board.gpio_posts.get(i) {
                Some(&(gpio, _)) => match self.soc.pad_drive(gpio) {
                    PadDrive::High => (HIGH_V, R_DRIVE),
                    PadDrive::Low => (0.0, R_DRIVE),
                    PadDrive::PullUp => (HIGH_V, R_PULL),
                    PadDrive::PullDown => (0.0, R_PULL),
                    PadDrive::Released => (0.0, R_FLOAT),
                },
                None => (HIGH_V, R_RST_PULLUP),
            };
            let internal = self.base.nodes[posts + i];
            st.update_voltage_source(0, internal, vs as usize, v);
            st.stamp_resistor(internal, self.base.nodes[self.drive_post(i)], r);
        }
    }

    fn start_iteration(&mut self, st: &mut State) {
        for &(_, post) in self.board.gpio_posts {
            st.pin_traces.announce(self.base.nodes[post]);
        }
    }

    fn runs_firmware(&self) -> bool {
        true
    }

    /// The chip runs here rather than in `step_finished`: after every
    /// element has taken the step in, and with the parts that answer pins
    /// within reach.
    fn run_firmware(&mut self, st: &mut State, devices: &mut [&mut dyn PinDevice]) {
        let from = self.soc.bus.now;
        let mut levels = 0u32;
        for &(gpio, post) in self.board.gpio_posts {
            if self.post_volts(post) > THRESHOLD {
                levels |= 1 << gpio;
            }
        }
        if levels != self.levels {
            self.levels = levels;
            self.soc.set_pad_levels(levels);
        }
        // Header pins on one node (through wires or labels) hear each other
        // inside the run: a jumper from MOSI to MISO is a loopback.
        let gpio_posts = self.board.gpio_posts;
        let mut groups: Vec<(NodeRef, u32)> = Vec::new();
        for &(gpio, post) in gpio_posts {
            let node = st.pin_traces.canonical(self.base.nodes[post]);
            if node == 0 {
                continue;
            }
            match groups.iter_mut().find(|g| g.0 == node) {
                Some(g) => g.1 |= 1 << gpio,
                None => groups.push((node, 1 << gpio)),
            }
        }
        self.soc.set_pad_links(
            groups
                .into_iter()
                .map(|g| g.1)
                .filter(|m| m.count_ones() > 1)
                .collect(),
        );
        // GPIO0..GPIO5 are the ADC inputs.
        let mut adc = [0.0; 6];
        for &(gpio, post) in self.board.gpio_posts {
            if gpio < adc.len() {
                adc[gpio] = self.post_volts(post);
            }
        }
        self.soc.set_pad_voltages(adc);
        // A board without a RST pin is never held.
        let held = self
            .board
            .rst_post
            .is_some_and(|p| self.post_volts(p) < THRESHOLD);
        if held {
            self.in_reset = true;
        } else if self.in_reset {
            self.in_reset = false;
            self.power_on();
            self.soc.set_pad_levels(self.levels);
        }
        // The two-wire bus, as the Uno does it: a picture of what is wired to
        // the I²C pads before the chip runs, its traffic to those same
        // devices afterwards. Until the sketch routes the controller to
        // pads, the Arduino core's defaults are assumed (SDA IO8, SCL IO9),
        // so a Wire.begin() and a first transfer inside one step still find
        // the bus.
        let (sda_pad, scl_pad) = self.soc.i2c_pads().unwrap_or((8, 9));
        let bus_nodes = self.pad_node(sda_pad).zip(self.pad_node(scl_pad));
        if let Some((sda, scl)) = bus_nodes {
            self.soc.set_i2c_bus(st.i2c.snapshot(sda, scl));
        }
        // Serial lines ([`crate::uart`]): each UART hears the line its RX pad
        // is wired to, and puts what it sent on the line its TX pad is on.
        for n in 0..2 {
            let (_, rx) = self.soc.uart_pads(n);
            let Some(node) = rx.and_then(|p| self.pad_node(p)) else {
                continue;
            };
            let node = st.pin_traces.canonical(node);
            let baud = self.soc.uart_baud(n);
            let got = st.uart.receive(node, baud, &mut self.uart_cursor[n]);
            self.framing_errors += got.framing_errors;
            if !got.bytes.is_empty() {
                self.soc.line_in(n, &got.bytes);
            }
        }
        if self.firmware_loaded() && !held && self.ticks_per_step > 0 {
            self.run_chip(st, devices);
        }
        let traffic = self.soc.take_i2c_traffic();
        if let Some((sda, scl)) = bus_nodes {
            st.i2c.deliver(sda, scl, &traffic);
        }
        for n in 0..2 {
            let sent = self.soc.take_line_out(n);
            let (tx, _) = self.soc.uart_pads(n);
            let Some(node) = tx.and_then(|p| self.pad_node(p)) else {
                continue;
            };
            let node = st.pin_traces.canonical(node);
            let baud = self.soc.uart_baud(n);
            for byte in sent {
                st.uart.send(node, byte, baud);
            }
        }
        let to = self.soc.bus.now;
        self.publish_pin_traces(st, from, to);
    }

    fn calculate_current(&mut self, _st: &mut State) {}

    fn reset(&mut self) {
        self.power_on();
        // The LED keeps its colour through the chip's RST, as it is powered
        // from the board's 3V3, but not through a reset of the simulation.
        self.rgb_led = rgb_led();
        self.in_reset = false;
        self.levels = 0;
        self.drive_current.fill(0.0);
        self.drive_curcount.fill(0.0);
        let n = self.base.volts.len();
        self.base.volts[..n].fill(0.0);
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let x = self.base.x;
        let y = self.base.y;
        let b = self.board;
        let (bw, bh) = (b.width, b.height());

        // The PCB and the module's shield can.
        d.set_color(&crate::color::Color::rgb(36, 36, 40));
        d.fill_rect(x + 8, y, bw - 16, bh);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(x + 8, y, bw - 16, bh);
        d.set_color(&crate::color::Color::rgb(170, 172, 176));
        let (cx, cy, cw, ch) = b.can;
        d.fill_rect(x + cx, y + cy, cw, ch);

        let curcounts = self.drive_curcount.clone();
        for i in 0..self.pins.len() {
            let g = self.pins[i];
            let col = ctx.voltage_color(self.post_volts(i), hl);
            d.set_color(&col);
            crate::elm::draw_thick_line(d, g.stub, g.post);
            if let Some(di) = (0..self.drive_count()).find(|&k| self.drive_post(k) == i) {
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

        // Outputs driven high get a marker at the header.
        for &(gpio, post) in b.gpio_posts {
            if self.soc.pad_drive(gpio) == PadDrive::High {
                let g = self.pins[post];
                d.set_color(&crate::color::Color::RED);
                d.fill_rect(g.post.x - 2, g.post.y - 2, 4, 4);
            }
        }

        // The on-board LED. An RGB LED's colour is drawn brighter than the
        // bytes say, so that the dim values sketches use (the core's
        // RGB_BRIGHTNESS is 64) still read as a colour on screen; an LED that
        // is off is dark grey.
        let led = match b.led {
            OnboardLed::Rgb => shown_colour(self.rgb_led.pixel(0)),
            OnboardLed::ActiveLow if self.plain_led_lit() => crate::color::Color::rgb(60, 120, 255),
            OnboardLed::ActiveLow => crate::color::Color::rgb(64, 64, 64),
        };
        d.set_color(&led);
        d.fill_rect(x + bw / 2 - 6, y + b.led_y, 12, 12);
        d.set_color(&ctx.s.light_gray_color.clone());
        d.draw_rect(x + bw / 2 - 6, y + b.led_y, 12, 12);

        d.set_color(&crate::color::Color::rgb(30, 30, 30));
        d.set_font(11.0, true);
        let title = "ESP32-C3";
        let w = ctx.measure(title, 11.0, true);
        d.draw_string(title, x + bw / 2 - (w / 2.0) as i32, y + b.title_y);
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(9.0, false);
        let status = match (&self.boot_error, self.flash.is_empty()) {
            (Some(_), _) => "firmware does not boot".to_string(),
            (None, true) => "no firmware".to_string(),
            (None, false) => format!("{} KiB firmware", self.token.len() * 3 / 4 / 1024),
        };
        let w = ctx.measure(&status, 9.0, false);
        d.draw_string(&status, x + bw / 2 - (w / 2.0) as i32, y + b.status_y);
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        // How much firmware time each timestep carries. 800 keeps the chip's
        // clock in step with the circuit's at the default 5 µs; firmware that
        // waits a lot (`delay`, a slow bus) wants far more.
        (n == 0).then(|| {
            EditInfo::text(
                "Clock ticks per timestep (160 MHz)",
                self.ticks_per_step as f64,
            )
            .with_dimensionless(true)
            .with_no_sliders(true)
        })
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 && ei.value.is_finite() {
            // A second of firmware per step at most.
            self.ticks_per_step = (ei.value.round() as i64).clamp(0, TICKS_PER_SECOND as i64);
        }
    }

    fn load_firmware_bin(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.set_firmware_bin(bytes)
    }

    fn load_firmware_hex(&mut self, _hex: &str) -> Result<(), String> {
        Err("the ESP32-C3 takes a .bin image, not Intel HEX".to_string())
    }

    fn take_serial(&mut self) -> Option<Vec<u8>> {
        Some(self.soc.take_console())
    }

    fn serial_input(&mut self, bytes: &[u8]) {
        self.soc.console_input(bytes);
    }

    fn firmware_info(&self) -> Option<String> {
        self.firmware_loaded().then(|| {
            format!(
                "{} KiB flash, {:.3} s run{}",
                self.flash.len() / 1024,
                self.soc.bus.now as f64 / TICKS_PER_SECOND as f64,
                if self.soc.console_on_usb() {
                    ", serial on USB"
                } else {
                    ""
                }
            )
        })
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = self.board.name.to_string();
        arr[1] = match (&self.boot_error, self.flash.is_empty()) {
            (Some(e), _) => format!("firmware does not boot: {e}"),
            (None, true) => "no firmware loaded".to_string(),
            (None, false) => format!("{} KiB flash image", self.flash.len() / 1024),
        };
        arr[2] = format!(
            "time: {:.6} s",
            self.soc.bus.now as f64 / TICKS_PER_SECOND as f64
        );
        arr[3] = match self.soc.halt() {
            Some(h) => format!("halted: {h}"),
            None => format!("PC {:#010x}", self.soc.hart.pc),
        };
        match self.board.led {
            OnboardLed::Rgb => {
                if let Some((r, g, b)) = self.rgb_led.pixel(0) {
                    arr[4] = format!("RGB LED: {r} {g} {b}");
                }
            }
            OnboardLed::ActiveLow => {
                let lit = if self.plain_led_lit() { "on" } else { "off" };
                arr[4] = format!("LED: {lit}");
            }
        }
        if self.soc.console_on_usb() {
            arr[5] = "serial console: USB Serial/JTAG".to_string();
        }
    }
}

pub const OWNED_TYPES: &[i32] = &[ESP32C3_DEVKIT_DUMP_TYPE, ESP32C3_SUPER_MINI_DUMP_TYPE];
pub const OWNED_CLASSES: &[&str] = &[CLASS_NAME, SUPER_MINI_CLASS_NAME];

/// Every ESP32-C3 board this family builds.
static BOARDS: [&Board; 2] = [&DEVKITM1, &SUPER_MINI];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    BOARDS.iter().find(|b| b.dump_type == tint).map(|b| b.kind)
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
    let board = BOARDS.iter().find(|b| b.dump_type == tint)?;
    Some(Box::new(Esp32c3Elm::undump_board(
        board, x1, y1, x2, y2, f, toks,
    )?))
}

pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    _models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    let board = BOARDS.iter().find(|b| b.class_name == name)?;
    Some(Box::new(Esp32c3Elm::new_board(board, x1, y1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, ALL_KINDS};

    #[test]
    fn it_is_its_own_kind() {
        let e = Esp32c3Elm::new(0, 0);
        assert_eq!(e.kind(), ElmKind::Esp32c3DevKit);
        assert!(!is_a(ElmKind::Esp32c3DevKit, ElmKind::ChipElm));
        assert!(ALL_KINDS.contains(&ElmKind::Esp32c3DevKit));
    }

    #[test]
    fn the_headers_follow_j1_and_j3() {
        let e = Esp32c3Elm::new(96, 64);
        assert_eq!(e.post_count(), 30);
        // J1 pin 1 (GND) and pin 15 (GND) on the left.
        assert_eq!((e.post(0).x, e.post(0).y), (96, 80));
        assert_eq!((e.post(14).x, e.post(14).y), (96, 304));
        // J3 pin 6 is IO8, on the right.
        assert_eq!(DEVKITM1.labels[20], "IO8");
        assert_eq!((e.post(20).x, e.post(20).y), (240, 160));
        assert!(e.has_ground_connection(20), "IO8 is driven");
        assert!(e.has_ground_connection(6), "RST is driven");
        assert!(!e.has_ground_connection(1), "3V3 is passive");
    }

    #[test]
    fn every_gpio_post_names_its_gpio_on_every_board() {
        for board in BOARDS {
            assert_eq!(board.labels.len(), 2 * board.rows, "{}", board.name);
            for &(gpio, post) in board.gpio_posts {
                let named = match gpio {
                    21 => "TX".to_string(),
                    20 => "RX".to_string(),
                    g => format!("IO{g}"),
                };
                assert_eq!(board.labels[post], named, "{}", board.name);
            }
            // Every label that names a GPIO is a driven post.
            for (post, label) in board.labels.iter().enumerate() {
                let driven = board.gpio_posts.iter().any(|&(_, p)| p == post);
                let gpio_like = label.starts_with("IO") || *label == "TX" || *label == "RX";
                assert_eq!(driven, gpio_like, "{} post {post} {label}", board.name);
            }
        }
    }

    #[test]
    fn the_super_mini_has_eight_pins_a_side_and_no_rst() {
        let e = Esp32c3Elm::new_board(&SUPER_MINI, 0, 0);
        assert_eq!(e.kind(), ElmKind::Esp32c3SuperMini);
        assert_eq!(e.post_count(), 16);
        assert_eq!(e.voltage_source_count(), 13, "thirteen GPIOs, no RST");
        // Left, top to bottom: 5V, GND, 3V3, IO4..IO0.
        assert_eq!(
            SUPER_MINI.labels[..8],
            ["5V", "GND", "3V3", "IO4", "IO3", "IO2", "IO1", "IO0"]
        );
        assert_eq!((e.post(7).x, e.post(7).y), (0, 128), "IO0");
        // Right: IO5 at the top, TX at the bottom.
        assert_eq!((e.post(8).x, e.post(8).y), (112, 16), "IO5");
        assert_eq!((e.post(15).x, e.post(15).y), (112, 128), "TX");
        assert_eq!(e.dump(), "233 0 0 112 144 0 800 -");
        assert!(!e.plain_led_lit(), "released at power-on");
    }

    #[test]
    fn ticks_per_step_is_editable_and_saved() {
        let mut e = Esp32c3Elm::new(0, 0);
        let mut st = State::default();
        let mut row = e.edit_info(0).expect("one row");
        assert_eq!(row.value, 800.0);
        assert!(e.edit_info(1).is_none());
        row.value = 80_000.0;
        e.set_edit_value(0, &row, &mut st);
        assert!(
            e.dump().starts_with("231 0 0 144 256 0 80000 -"),
            "{}",
            e.dump()
        );
        // Out of range values are held to [0, one second].
        row.value = -5.0;
        e.set_edit_value(0, &row, &mut st);
        assert_eq!(e.ticks_per_step, 0);
        row.value = 1e12;
        e.set_edit_value(0, &row, &mut st);
        assert_eq!(e.ticks_per_step, TICKS_PER_SECOND as i64);
    }

    #[test]
    fn an_empty_board_dumps_as_a_fixed_point() {
        let e = Esp32c3Elm::new(32, 48);
        let line = e.dump();
        assert!(line.starts_with("231 32 48 176 304 0 800 -"), "{line}");
        let parts: Vec<&str> = line.splitn(7, ' ').collect();
        let mut t = Tokens::new(parts[6]);
        let e2 = Esp32c3Elm::undump(32, 48, 176, 304, 0, &mut t).unwrap();
        assert_eq!(e2.dump(), line);
    }

    /// Clock `grb` out as WS2812 pulses from `t`, then the line stays low.
    fn send(led: &mut Ws2812Chain, t: u64, grb: u32) -> u64 {
        let bit = TICKS_PER_SECOND / 800_000; // 1.25 µs a bit
        let mut t = t;
        for k in (0..24).rev() {
            let high = if grb >> k & 1 != 0 {
                bit * 2 / 3
            } else {
                bit / 3
            };
            led.edge(t, true, TICKS_PER_SECOND);
            led.edge(t + high, false, TICKS_PER_SECOND);
            t += bit;
        }
        t
    }

    /// 50 µs of low ends a frame.
    const WS2812_RESET_TICKS: u64 = TICKS_PER_SECOND / 20_000;

    #[test]
    fn the_rgb_led_latches_grb_after_a_reset_gap() {
        let mut led = rgb_led();
        // Green 0x14, red 0x0A, blue 0x1E: what rgbLedWrite(8, 10, 20, 30) sends.
        let end = send(&mut led, 1000, 0x14_0A_1E);
        led.settle(end + 100, TICKS_PER_SECOND);
        assert_eq!(led.pixel(0), None, "not latched before 50 µs of low");
        led.settle(end + WS2812_RESET_TICKS, TICKS_PER_SECOND);
        assert_eq!(led.pixel(0), Some((10, 20, 30)));
        // A short frame is dropped; the colour stays.
        led.edge(end + 20_000, true, TICKS_PER_SECOND);
        led.edge(end + 20_064, false, TICKS_PER_SECOND);
        led.settle(end + 40_000, TICKS_PER_SECOND);
        assert_eq!(led.pixel(0), Some((10, 20, 30)));
        // The next frame replaces it; a rising edge after the gap also
        // latches what came before.
        let end = send(&mut led, end + 50_000, 0x00_FF_00);
        let _ = send(&mut led, end + WS2812_RESET_TICKS, 0);
        assert_eq!(led.pixel(0), Some((255, 0, 0)));
    }

    #[test]
    fn refuses_hex_and_garbage() {
        let mut e = Esp32c3Elm::new(0, 0);
        assert!(e.load_firmware_hex(":00000001FF").is_err());
        assert!(e.load_firmware_bin(b"nonsense").is_err());
        assert!(!e.firmware_loaded());
    }
}

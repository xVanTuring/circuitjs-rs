// SPDX-License-Identifier: GPL-2.0-or-later
//! Sensors for microcontroller sketches: the HC-SR04 ultrasonic ranger and
//! the DHT22 temperature and humidity sensor.
//!
//! CircuitJS1 has none of these, so they are additions modelled on the parts
//! Wokwi offers and their datasheets, not ports. What they share is that the
//! firmware waits on their answer: `pulseIn` times the HC-SR04's echo to the
//! microsecond, starting a few hundred microseconds after the trigger it sent.
//! So each offers a [`PinDevice`] a board runs its core against
//! ([`crate::pin_device`]), and reads its pins as voltages when no board
//! drives them.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, NodeRef, Point};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::pin_device::PinDevice;
use crate::pin_trace::PinDrive;
use crate::sim::State;

/// Next free after the stepper motor and the A4988 (226, 227).
pub const HCSR04_DUMP_TYPE: i32 = 228;

const PITCH: i32 = 16;

// ---------------------------------------------------------------------------
// HC-SR04
// ---------------------------------------------------------------------------

/// The echo is high for 58 µs per centimetre of range: the datasheet's
/// "uS / 58 = centimeters", which is also Wokwi's table.
pub const ECHO_PER_CM: f64 = 58e-6;
/// The shortest trigger the module answers ("a 10uS level signal").
pub const MIN_TRIGGER: f64 = 10e-6;
/// Between the end of the trigger and the echo rising the module sends its
/// burst: eight cycles at 40 kHz.
pub const BURST: f64 = 8.0 / 40_000.0;
/// The range the module measures, and Wokwi's slider covers.
pub const MIN_CM: f64 = 2.0;
pub const MAX_CM: f64 = 400.0;

/// The ranger itself, as a board's firmware meets it on TRIG and ECHO.
#[derive(Clone, Debug, PartialEq)]
pub struct Hcsr04 {
    /// What it is pointed at, in centimetres.
    pub distance: f64,
    pub powered: bool,
    /// Where TRIG went high, on the board's clock.
    trig_rose: Option<u64>,
    /// ECHO's level, and the edges it has coming on the board's clock.
    echo: bool,
    pending: Vec<(u64, bool)>,
    /// The width of the last echo sent, in seconds.
    pub last_echo: Option<f64>,
    /// A board drove TRIG since the element last looked.
    served: bool,
}

impl Hcsr04 {
    pub fn new(distance: f64) -> Self {
        Hcsr04 {
            distance: distance.clamp(MIN_CM, MAX_CM),
            powered: false,
            trig_rose: None,
            echo: false,
            pending: Vec::new(),
            last_echo: None,
            served: false,
        }
    }

    pub fn echo(&self) -> bool {
        self.echo
    }

    /// The echo width for the current distance, in seconds.
    pub fn echo_width(&self) -> f64 {
        self.distance * ECHO_PER_CM
    }

    /// TRIG went low after `width` seconds high: send a measurement, unless
    /// one is still under way or the pulse was too short to count. Returns
    /// when the echo rises and falls, in seconds after the trigger ended.
    fn trigger(&mut self, width: f64) -> Option<(f64, f64)> {
        let busy = self.echo || !self.pending.is_empty();
        if !self.powered || busy || width < MIN_TRIGGER {
            return None;
        }
        let echo = self.echo_width();
        self.last_echo = Some(echo);
        Some((BURST, BURST + echo))
    }
}

/// Seconds as cycles of a clock at `hz`, to the nearest cycle.
fn cycles(seconds: f64, hz: u64) -> u64 {
    (seconds * hz as f64).round() as u64
}

const SONAR_POSTS: usize = 4;
const VCC: usize = 0;
const TRIG: usize = 1;
const ECHO: usize = 2;
const GND: usize = 3;
const SONAR_LABELS: [&str; SONAR_POSTS] = ["VCC", "TRIG", "ECHO", "GND"];
const SONAR_BODY_X: i32 = 16;
const SONAR_W: i32 = 128;
const SONAR_TOP: i32 = -24;
const SONAR_H: i32 = 96;

/// About 15 mA from 5 V, and the least supply it works on.
const R_SUPPLY: f64 = 330.0;
const MIN_SUPPLY: f64 = 4.0;
const R_IN: f64 = 1e8;
const R_OUT: f64 = 25.0;
const R_OFF: f64 = 1e8;
const THRESHOLD: f64 = 2.5;

/// An HC-SR04 on VCC, TRIG, ECHO and GND.
pub struct Hcsr04Elm {
    base: Base,
    sonar: Hcsr04,
    /// The echo source.
    vs: i32,
    out_current: f64,
    /// Voltages: TRIG's level, when it went high, and echo edges on the
    /// simulation's clock.
    trig_high: bool,
    trig_rose_at: f64,
    pending_sim: Vec<(f64, bool)>,
    /// GND and VCC as last sampled; ECHO drives between them.
    rail: (f64, f64),
}

impl Hcsr04Elm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with_distance(x, y, 100.0)
    }

    fn with_distance(x: i32, y: i32, distance: f64) -> Self {
        let mut e = Hcsr04Elm {
            base: Base::at(x, y),
            sonar: Hcsr04::new(distance),
            vs: -1,
            out_current: 0.0,
            trig_high: false,
            trig_rose_at: 0.0,
            pending_sim: Vec::new(),
            rail: (0.0, 0.0),
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let distance = toks.next_f64().unwrap_or(100.0);
        let mut e = Hcsr04Elm::with_distance(x1, y1, distance);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn sonar(&self) -> &Hcsr04 {
        &self.sonar
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }
}

impl PinDevice for Hcsr04Elm {
    fn device_nodes(&self) -> Vec<NodeRef> {
        vec![self.base.nodes[TRIG], self.base.nodes[ECHO]]
    }

    fn pin_driven(&mut self, pin: usize, drive: PinDrive, cycle: u64, hz: u64) {
        if pin != 0 {
            return;
        }
        let s = &mut self.sonar;
        s.served = true;
        let high = drive.level() == Some(true);
        match (s.trig_rose, high) {
            (None, true) => s.trig_rose = Some(cycle),
            (Some(rose), false) => {
                s.trig_rose = None;
                let width = (cycle - rose) as f64 / hz as f64;
                if let Some((up, down)) = s.trigger(width) {
                    s.pending = vec![
                        (cycle + cycles(up, hz), true),
                        (cycle + cycles(down, hz), false),
                    ];
                }
            }
            _ => {}
        }
    }

    fn next_change(&self) -> Option<u64> {
        self.sonar.pending.first().map(|&(c, _)| c)
    }

    fn advance_to(&mut self, cycle: u64) {
        let s = &mut self.sonar;
        while let Some(&(c, level)) = s.pending.first() {
            if c > cycle {
                break;
            }
            s.echo = level;
            s.pending.remove(0);
        }
    }

    fn pin_output(&self, pin: usize) -> PinDrive {
        match pin {
            1 if self.sonar.powered => {
                if self.sonar.echo {
                    PinDrive::High
                } else {
                    PinDrive::Low
                }
            }
            _ => PinDrive::Released,
        }
    }
}

impl Elm for Hcsr04Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Hcsr04
    }
    fn dump_type(&self) -> i32 {
        HCSR04_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.sonar.distance)
    }
    fn post_count(&self) -> usize {
        SONAR_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(SONAR_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }
    fn internal_node_count(&self) -> usize {
        1
    }
    fn voltage_source_count(&self) -> usize {
        1
    }
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(SONAR_POSTS - 1);
        self.base.x2 = x + SONAR_BODY_X + SONAR_W;
        self.base.y2 = y + (SONAR_POSTS as i32 - 1) * PITCH;
        self.set_bbox(
            x,
            y + SONAR_TOP,
            x + SONAR_BODY_X + SONAR_W,
            y + SONAR_TOP + SONAR_H,
        );
    }

    fn set_voltage_source(&mut self, _j: usize, vs: i32) {
        self.vs = vs;
    }

    fn set_current(&mut self, vn: i32, c: f64) {
        if vn == self.vs {
            self.out_current = c;
        }
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n: usize) -> bool {
        n == ECHO
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == ECHO {
            self.out_current
        } else {
            0.0
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[VCC], n[GND], R_SUPPLY);
        st.stamp_resistor(n[TRIG], n[GND], R_IN);
        if self.vs >= 0 {
            let internal = n[SONAR_POSTS];
            st.stamp_voltage_source_dynamic(0, internal, self.vs as usize);
            st.stamp_non_linear(internal);
            st.stamp_non_linear(n[ECHO]);
        }
    }

    fn do_step(&mut self, st: &mut State) {
        if self.vs < 0 {
            return;
        }
        let (gnd, vcc) = self.rail;
        let (v, r) = match self.pin_output(1) {
            PinDrive::High => (vcc, R_OUT),
            PinDrive::Low => (gnd, R_OUT),
            PinDrive::PullUp | PinDrive::PullDown | PinDrive::Released => (gnd, R_OFF),
        };
        let internal = self.base.nodes[SONAR_POSTS];
        st.update_voltage_source(0, internal, self.vs as usize, v);
        st.stamp_resistor(internal, self.base.nodes[ECHO], r);
    }

    fn step_finished(&mut self, st: &mut State) {
        let gnd = self.base.volts[GND];
        let vcc = self.base.volts[VCC];
        self.rail = (gnd, vcc);
        self.sonar.powered = vcc - gnd > MIN_SUPPLY;

        // A board drove TRIG in its last run: the echo is its business.
        // Otherwise TRIG is a voltage, timed on the simulation's clock.
        if std::mem::take(&mut self.sonar.served) {
            self.pending_sim.clear();
            return;
        }
        let high = self.base.volts[TRIG] - gnd > THRESHOLD;
        if high && !self.trig_high {
            self.trig_rose_at = st.t;
        } else if !high && self.trig_high {
            // The trigger's width, give or take a timestep.
            let width = st.t - self.trig_rose_at + 0.5 * st.time_step;
            if self.pending_sim.is_empty() {
                if let Some((up, down)) = self.sonar.trigger(width) {
                    self.pending_sim = vec![(st.t + up, true), (st.t + down, false)];
                }
            }
        }
        self.trig_high = high;
        while let Some(&(t, level)) = self.pending_sim.first() {
            if t > st.t {
                break;
            }
            self.sonar.echo = level;
            self.pending_sim.remove(0);
        }
    }

    fn reset(&mut self) {
        let distance = self.sonar.distance;
        self.sonar = Hcsr04::new(distance);
        self.trig_high = false;
        self.pending_sim.clear();
        self.out_current = 0.0;
        self.base.volts.fill(0.0);
    }

    fn pin_device(&mut self) -> Option<&mut dyn PinDevice> {
        Some(self)
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "HC-SR04 ultrasonic sensor".to_string();
        arr[1] = format!("distance = {} cm", self.sonar.distance);
        arr[2] = match self.sonar.last_echo {
            Some(w) => format!("echo = {:.2} ms", w * 1e3),
            None => "no measurement yet".to_string(),
        };
        if !self.sonar.powered {
            arr[3] = "unpowered".to_string();
        }
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        (n == 0).then(|| EditInfo::text("Distance (cm)", self.sonar.distance))
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 && ei.value.is_finite() {
            self.sonar.distance = ei.value.clamp(MIN_CM, MAX_CM);
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let body_x = x + SONAR_BODY_X;
        let body_y = y + SONAR_TOP;

        for n in 0..SONAR_POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: body_x, y: p.y });
        }

        d.set_color(&Color::rgb(24, 84, 150));
        d.fill_rect(body_x, body_y, SONAR_W, SONAR_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(body_x, body_y, SONAR_W, SONAR_H);

        // The two transducers, right of the pin labels.
        for cx in [body_x + 58, body_x + 102] {
            let cy = body_y + 40;
            d.set_color(&Color::rgb(190, 190, 195));
            d.fill_oval(cx - 20, cy - 20, 40, 40);
            d.set_color(&Color::rgb(40, 40, 44));
            d.fill_oval(cx - 14, cy - 14, 28, 28);
        }

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in SONAR_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, body_x + 3, p.y + 3);
            crate::elm::draw_post(d, p, &white);
        }
        d.set_font(9.0, false);
        d.draw_string("HC-SR04", body_x + 42, body_y + 12);
        let text = format!("{} cm", self.sonar.distance);
        let w = ctx.measure(&text, 9.0, false) as i32;
        d.draw_string(&text, body_x + SONAR_W - 6 - w, body_y + SONAR_H - 6);
    }
}

// ---------------------------------------------------------------------------
// DHT22
// ---------------------------------------------------------------------------

/// Next free after the 74HC165 (229).
pub const DHT22_DUMP_TYPE: i32 = 230;

/// The AM2302/DHT22 datasheet's single-bus timing, in seconds. The host holds
/// the line low to start (the datasheet asks for at least 1 ms; the sensor
/// here answers anything from 0.8 ms, as a tolerant part would); after it lets
/// go the sensor waits, pulls low 80 µs and releases 80 µs, then sends forty
/// bits of 50 µs low and 26 µs (a zero) or 70 µs (a one) high, and ends with
/// 50 µs low.
pub const DHT_MIN_START: f64 = 800e-6;
pub const DHT_REPLY_AFTER: f64 = 30e-6;
pub const DHT_ACK: f64 = 80e-6;
pub const DHT_BIT_LOW: f64 = 50e-6;
pub const DHT_ZERO_HIGH: f64 = 26e-6;
pub const DHT_ONE_HIGH: f64 = 70e-6;
/// Wokwi's slider ranges, which are the sensor's.
pub const DHT_TEMPERATURE: (f64, f64) = (-40.0, 80.0);
pub const DHT_HUMIDITY: (f64, f64) = (0.0, 100.0);

/// The sensor as a board's firmware meets it on its data line.
#[derive(Clone, Debug, PartialEq)]
pub struct Dht22 {
    /// What it measures: °C and percent relative humidity.
    pub temperature: f64,
    pub humidity: f64,
    pub powered: bool,
    /// Where the host started pulling the line low, on the board's clock.
    host_low_since: Option<u64>,
    /// Whether the sensor is pulling the line low, and the changes to that
    /// it has coming.
    pulling: bool,
    pending: Vec<(u64, bool)>,
    /// Answers sent, for the info panel.
    pub replies: u32,
}

impl Dht22 {
    pub fn new(temperature: f64, humidity: f64) -> Self {
        Dht22 {
            temperature: temperature.clamp(DHT_TEMPERATURE.0, DHT_TEMPERATURE.1),
            humidity: humidity.clamp(DHT_HUMIDITY.0, DHT_HUMIDITY.1),
            powered: false,
            host_low_since: None,
            pulling: false,
            pending: Vec::new(),
            replies: 0,
        }
    }

    /// The five bytes it sends: humidity and temperature in tenths, the
    /// temperature's top bit its sign, then their sum.
    pub fn frame(&self) -> [u8; 5] {
        let rh = (self.humidity * 10.0).round() as u16;
        let tenths = (self.temperature.abs() * 10.0).round() as u16;
        let t = tenths | if self.temperature < 0.0 { 0x8000 } else { 0 };
        let b = [(rh >> 8) as u8, rh as u8, (t >> 8) as u8, t as u8];
        let sum = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        [b[0], b[1], b[2], b[3], sum]
    }

    /// The host let go of the line at `cycle`: the answer, as edges of the
    /// sensor's own pull (`true` = pulling low) on a clock of `hz`.
    fn reply(&self, cycle: u64, hz: u64) -> Vec<(u64, bool)> {
        let mut t = DHT_REPLY_AFTER;
        let mut edges = Vec::new();
        let mut edge = |t: f64, low: bool| {
            edges.push((cycle + (t * hz as f64).round() as u64, low));
        };
        edge(t, true);
        t += DHT_ACK;
        edge(t, false);
        t += DHT_ACK;
        for byte in self.frame() {
            for bit in (0..8).rev() {
                edge(t, true);
                t += DHT_BIT_LOW;
                edge(t, false);
                t += if byte & (1 << bit) != 0 {
                    DHT_ONE_HIGH
                } else {
                    DHT_ZERO_HIGH
                };
            }
        }
        edge(t, true);
        t += DHT_BIT_LOW;
        edge(t, false);
        edges
    }
}

const DHT_POSTS: usize = 4;
const DHT_VCC: usize = 0;
const DHT_SDA: usize = 1;
const DHT_GND: usize = 3;
const DHT_LABELS: [&str; DHT_POSTS] = ["VCC", "SDA", "NC", "GND"];
const DHT_BODY_X: i32 = 16;
const DHT_W: i32 = 80;
const DHT_TOP: i32 = -24;
const DHT_H: i32 = 96;
/// About 1.5 mA while measuring, and the least supply it works on.
const DHT_R_SUPPLY: f64 = 3300.0;
const DHT_MIN_SUPPLY: f64 = 3.0;

/// A DHT22 on VCC, SDA, NC and GND.
pub struct Dht22Elm {
    base: Base,
    dht: Dht22,
    /// The source pulling SDA low.
    vs: i32,
    out_current: f64,
    gnd: f64,
}

impl Dht22Elm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with_reading(x, y, 24.0, 40.0)
    }

    fn with_reading(x: i32, y: i32, temperature: f64, humidity: f64) -> Self {
        let mut e = Dht22Elm {
            base: Base::at(x, y),
            dht: Dht22::new(temperature, humidity),
            vs: -1,
            out_current: 0.0,
            gnd: 0.0,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let temperature = toks.next_f64().unwrap_or(24.0);
        let humidity = toks.next_f64().unwrap_or(40.0);
        let mut e = Dht22Elm::with_reading(x1, y1, temperature, humidity);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn dht(&self) -> &Dht22 {
        &self.dht
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }
}

impl PinDevice for Dht22Elm {
    fn device_nodes(&self) -> Vec<NodeRef> {
        vec![self.base.nodes[DHT_SDA]]
    }

    fn pin_driven(&mut self, _pin: usize, drive: PinDrive, cycle: u64, hz: u64) {
        let s = &mut self.dht;
        if drive == PinDrive::Low {
            s.host_low_since.get_or_insert(cycle);
            return;
        }
        let Some(since) = s.host_low_since.take() else {
            return;
        };
        let held = (cycle - since) as f64 / hz as f64;
        if s.powered && s.pending.is_empty() && !s.pulling && held >= DHT_MIN_START {
            s.pending = s.reply(cycle, hz);
            s.replies += 1;
        }
    }

    fn next_change(&self) -> Option<u64> {
        self.dht.pending.first().map(|&(c, _)| c)
    }

    fn advance_to(&mut self, cycle: u64) {
        let s = &mut self.dht;
        let due = s.pending.iter().take_while(|&&(c, _)| c <= cycle).count();
        if let Some(&(_, low)) = s.pending[..due].last() {
            s.pulling = low;
        }
        s.pending.drain(..due);
    }

    fn pin_output(&self, _pin: usize) -> PinDrive {
        if self.dht.powered && self.dht.pulling {
            PinDrive::Low
        } else {
            PinDrive::Released
        }
    }
}

impl Elm for Dht22Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Dht22
    }
    fn dump_type(&self) -> i32 {
        DHT22_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.dump_base(),
            self.dht.temperature,
            self.dht.humidity
        )
    }
    fn post_count(&self) -> usize {
        DHT_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(DHT_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }
    fn internal_node_count(&self) -> usize {
        1
    }
    fn voltage_source_count(&self) -> usize {
        1
    }
    fn non_linear(&self) -> bool {
        true
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = self.post_point(0);
        self.base.point2 = self.post_point(DHT_POSTS - 1);
        self.base.x2 = x + DHT_BODY_X + DHT_W;
        self.base.y2 = y + (DHT_POSTS as i32 - 1) * PITCH;
        self.set_bbox(x, y + DHT_TOP, x + DHT_BODY_X + DHT_W, y + DHT_TOP + DHT_H);
    }

    fn set_voltage_source(&mut self, _j: usize, vs: i32) {
        self.vs = vs;
    }

    fn set_current(&mut self, vn: i32, c: f64) {
        if vn == self.vs {
            self.out_current = c;
        }
    }

    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n: usize) -> bool {
        n == DHT_SDA
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == DHT_SDA {
            self.out_current
        } else {
            0.0
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[DHT_VCC], n[DHT_GND], DHT_R_SUPPLY);
        st.stamp_resistor(n[DHT_SDA], n[DHT_GND], R_IN);
        if self.vs >= 0 {
            let internal = n[DHT_POSTS];
            st.stamp_voltage_source_dynamic(0, internal, self.vs as usize);
            st.stamp_non_linear(internal);
            st.stamp_non_linear(n[DHT_SDA]);
        }
    }

    /// Open drain: SDA is pulled to GND or let go; whatever pulls it up is
    /// outside (the board's pull-up, or a resistor).
    fn do_step(&mut self, st: &mut State) {
        if self.vs < 0 {
            return;
        }
        let r = match self.pin_output(0) {
            PinDrive::Low => R_OUT,
            _ => R_OFF,
        };
        let internal = self.base.nodes[DHT_POSTS];
        st.update_voltage_source(0, internal, self.vs as usize, self.gnd);
        st.stamp_resistor(internal, self.base.nodes[DHT_SDA], r);
    }

    fn step_finished(&mut self, _st: &mut State) {
        self.gnd = self.base.volts[DHT_GND];
        let powered = self.base.volts[DHT_VCC] - self.gnd > DHT_MIN_SUPPLY;
        if !powered {
            self.dht.pending.clear();
            self.dht.pulling = false;
            self.dht.host_low_since = None;
        }
        self.dht.powered = powered;
    }

    fn reset(&mut self) {
        let (t, h) = (self.dht.temperature, self.dht.humidity);
        self.dht = Dht22::new(t, h);
        self.out_current = 0.0;
        self.base.volts.fill(0.0);
    }

    fn pin_device(&mut self) -> Option<&mut dyn PinDevice> {
        Some(self)
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "DHT22 sensor".to_string();
        arr[1] = format!("temperature = {:.1} °C", self.dht.temperature);
        arr[2] = format!("humidity = {:.1} %", self.dht.humidity);
        arr[3] = if self.dht.powered {
            format!("replies = {}", self.dht.replies)
        } else {
            "unpowered".to_string()
        };
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::text("Temperature (°C)", self.dht.temperature)),
            1 => Some(EditInfo::text("Humidity (%)", self.dht.humidity)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if !ei.value.is_finite() {
            return;
        }
        match n {
            0 => self.dht.temperature = ei.value.clamp(DHT_TEMPERATURE.0, DHT_TEMPERATURE.1),
            1 => self.dht.humidity = ei.value.clamp(DHT_HUMIDITY.0, DHT_HUMIDITY.1),
            _ => {}
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let body_x = x + DHT_BODY_X;
        let body_y = y + DHT_TOP;

        for n in 0..DHT_POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: body_x, y: p.y });
        }

        // The white case, with the grille over the sensing element.
        d.set_color(&Color::rgb(235, 235, 230));
        d.fill_rect(body_x, body_y, DHT_W, DHT_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(body_x, body_y, DHT_W, DHT_H);
        d.set_color(&Color::rgb(170, 170, 165));
        for row in 0..4 {
            for col in 0..3 {
                d.fill_rect(body_x + 36 + col * 13, body_y + 8 + row * 13, 9, 9);
            }
        }

        d.set_color(&Color::rgb(40, 40, 40));
        d.set_font(8.0, false);
        for (n, label) in DHT_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, body_x + 3, p.y + 3);
        }
        d.set_font(9.0, false);
        let text = format!("{:.1}°C {:.0}%", self.dht.temperature, self.dht.humidity);
        d.draw_string(&text, body_x + 4, body_y + DHT_H - 6);
        let white = ctx.s.white_color.clone();
        for n in 0..DHT_POSTS {
            crate::elm::draw_post(d, self.post_point(n), &white);
        }
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[HCSR04_DUMP_TYPE, DHT22_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["Hcsr04Elm", "Dht22Elm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        HCSR04_DUMP_TYPE => Some(ElmKind::Hcsr04),
        DHT22_DUMP_TYPE => Some(ElmKind::Dht22),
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
        "Hcsr04Elm" => Some(Box::new(Hcsr04Elm::new(x1, y1))),
        "Dht22Elm" => Some(Box::new(Dht22Elm::new(x1, y1))),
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
        HCSR04_DUMP_TYPE => Some(Box::new(Hcsr04Elm::undump(x1, y1, x2, y2, f, toks)?)),
        DHT22_DUMP_TYPE => Some(Box::new(Dht22Elm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    const HZ: u64 = 16_000_000;

    fn powered(distance: f64) -> Hcsr04Elm {
        let mut e = Hcsr04Elm::new(0, 0);
        e.sonar = Hcsr04::new(distance);
        e.sonar.powered = true;
        e
    }

    #[test]
    fn a_trigger_sends_an_echo_58_us_wide_per_centimetre() {
        let mut e = powered(100.0);
        e.pin_driven(0, PinDrive::Low, 0, HZ);
        e.pin_driven(0, PinDrive::High, 1000, HZ);
        e.pin_driven(0, PinDrive::Low, 1000 + 176, HZ); // 11 µs
                                                        // Eight 40 kHz cycles (3200 cycles), then 5.8 ms (92_800 cycles).
        let up = 1176 + 3200;
        assert_eq!(e.next_change(), Some(up));
        e.advance_to(up - 1);
        assert_eq!(e.pin_output(1), PinDrive::Low);
        e.advance_to(up);
        assert_eq!(e.pin_output(1), PinDrive::High);
        assert_eq!(e.next_change(), Some(up + 92_800));
        e.advance_to(up + 92_800);
        assert_eq!(e.pin_output(1), PinDrive::Low);
        assert_eq!(e.next_change(), None);
        assert_eq!(e.pin_output(0), PinDrive::Released, "TRIG is an input");
    }

    #[test]
    fn a_short_trigger_or_no_supply_sends_nothing() {
        let mut e = powered(100.0);
        e.pin_driven(0, PinDrive::High, 0, HZ);
        e.pin_driven(0, PinDrive::Low, 100, HZ); // 6.25 µs
        assert_eq!(e.next_change(), None);

        let mut e = powered(100.0);
        e.sonar.powered = false;
        e.pin_driven(0, PinDrive::High, 0, HZ);
        e.pin_driven(0, PinDrive::Low, 200, HZ);
        assert_eq!(e.next_change(), None);
        assert_eq!(e.pin_output(1), PinDrive::Released);
    }

    #[test]
    fn a_trigger_during_an_echo_is_ignored() {
        let mut e = powered(10.0);
        e.pin_driven(0, PinDrive::High, 0, HZ);
        e.pin_driven(0, PinDrive::Low, 200, HZ);
        let pending = e.sonar.pending.clone();
        e.pin_driven(0, PinDrive::High, 300, HZ);
        e.pin_driven(0, PinDrive::Low, 500, HZ);
        assert_eq!(e.sonar.pending, pending);
    }

    #[test]
    fn the_distance_is_edited_saved_and_kept_in_range() {
        let e = registry::construct_element("Hcsr04Elm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Hcsr04);
        assert!(registry::is_ported(HCSR04_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(HCSR04_DUMP_TYPE),
            Some(ElmKind::Hcsr04)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Hcsr04));
        assert!(is_a(ElmKind::Hcsr04, ElmKind::CircuitElm));
        assert_eq!(e.dump(), "228 0 0 144 48 0 100");

        let mut e = Hcsr04Elm::new(0, 0);
        let mut st = State::default();
        let mut ei = e.edit_info(0).unwrap();
        assert_eq!(ei.name, "Distance (cm)");
        ei.value = 250.5;
        e.set_edit_value(0, &ei, &mut st);
        assert_eq!(e.dump(), "228 0 0 144 48 0 250.5");
        ei.value = 1000.0;
        e.set_edit_value(0, &ei, &mut st);
        assert_eq!(e.sonar().distance, MAX_CM);
        let mut toks = Tokens::new("37.5");
        let e = Hcsr04Elm::undump(0, 0, 144, 48, 0, &mut toks).unwrap();
        assert_eq!(e.sonar().distance, 37.5);
    }

    #[test]
    fn a_dht22_frame_is_tenths_with_a_sign_bit_and_a_checksum() {
        // The datasheet's own examples: 65.2 %RH and 35.1 °C are 0x028C and
        // 0x015F; -10.1 °C is 0x8065.
        assert_eq!(
            Dht22::new(35.1, 65.2).frame(),
            [0x02, 0x8C, 0x01, 0x5F, 0xEE]
        );
        let f = Dht22::new(-10.1, 65.2).frame();
        assert_eq!(&f[..4], &[0x02, 0x8C, 0x80, 0x65]);
        assert_eq!(
            f[4],
            0x02u8
                .wrapping_add(0x8C)
                .wrapping_add(0x80)
                .wrapping_add(0x65)
        );
    }

    fn powered_dht() -> Dht22Elm {
        let mut e = Dht22Elm::new(0, 0);
        e.dht.powered = true;
        e
    }

    /// The sensor's pull, sampled at `cycle`.
    fn pull_at(e: &mut Dht22Elm, cycle: u64) -> bool {
        e.advance_to(cycle);
        e.pin_output(0) == PinDrive::Low
    }

    #[test]
    fn a_dht22_answers_a_start_with_the_datasheets_timing() {
        let mut e = powered_dht(); // 24.0 °C, 40.0 %: 0x0190, 0x00F0, sum 0x81
        e.pin_driven(0, PinDrive::PullUp, 0, HZ);
        e.pin_driven(0, PinDrive::Low, 1000, HZ);
        e.pin_driven(0, PinDrive::PullUp, 1000 + 17_600, HZ); // 1.1 ms
        let released = 18_600u64;
        let us = |t: f64| released + (t * 16.0).round() as u64;
        assert!(!pull_at(&mut e, us(29.0)), "30 µs before it answers");
        assert!(pull_at(&mut e, us(30.0)));
        assert!(pull_at(&mut e, us(109.0)), "80 µs low");
        assert!(!pull_at(&mut e, us(110.0)));
        // The first bit is the top of 0x01: a zero, 50 µs low then 26 µs high.
        assert!(pull_at(&mut e, us(190.0)));
        assert!(!pull_at(&mut e, us(240.0)));
        assert!(pull_at(&mut e, us(266.0)), "the next bit starts");
        // Forty bits later the line is let go and nothing more is coming.
        e.advance_to(released + 16_000_000);
        assert_eq!(e.pin_output(0), PinDrive::Released);
        assert_eq!(e.next_change(), None);
        assert_eq!(e.dht().replies, 1);
    }

    #[test]
    fn a_dht22_ignores_a_short_start_and_answers_nothing_unpowered() {
        let mut e = powered_dht();
        e.pin_driven(0, PinDrive::Low, 0, HZ);
        e.pin_driven(0, PinDrive::PullUp, 8000, HZ); // 0.5 ms
        assert_eq!(e.next_change(), None);

        let mut e = Dht22Elm::new(0, 0);
        e.pin_driven(0, PinDrive::Low, 0, HZ);
        e.pin_driven(0, PinDrive::PullUp, 20_000, HZ);
        assert_eq!(e.next_change(), None);
        assert_eq!(e.pin_output(0), PinDrive::Released);
    }

    #[test]
    fn the_dht22_is_its_own_kind_and_keeps_its_reading_in_the_file() {
        let e = registry::construct_element("Dht22Elm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Dht22);
        assert!(registry::is_ported(DHT22_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(DHT22_DUMP_TYPE),
            Some(ElmKind::Dht22)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Dht22));
        assert_eq!(e.dump(), "230 0 0 96 48 0 24 40");

        let mut e = Dht22Elm::new(0, 0);
        let mut st = State::default();
        let mut t = e.edit_info(0).unwrap();
        t.value = -12.5;
        e.set_edit_value(0, &t, &mut st);
        let mut h = e.edit_info(1).unwrap();
        h.value = 150.0;
        e.set_edit_value(1, &h, &mut st);
        assert_eq!(e.dump(), "230 0 0 96 48 0 -12.5 100");
        let mut toks = Tokens::new("-3.2 55");
        let e = Dht22Elm::undump(0, 0, 96, 48, 0, &mut toks).unwrap();
        assert_eq!((e.dht().temperature, e.dht().humidity), (-3.2, 55.0));
    }
}

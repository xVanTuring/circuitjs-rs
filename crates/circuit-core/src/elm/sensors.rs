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
// DS18B20
// ---------------------------------------------------------------------------

/// The DS18B20 module's type code.
pub const DS18B20_DUMP_TYPE: i32 = 234;

/// The DS18B20's family code, the first byte of its ROM.
pub const DS_FAMILY: u8 = 0x28;
/// 1-Wire timing from the DS18B20 datasheet, in seconds. The host holds the
/// line low at least 480 µs to reset; the part here takes anything from
/// 440 µs, because a host's delay loop lands a few cycles either side of 480.
pub const DS_RESET_MIN: f64 = 440e-6;
/// After a reset the part waits 15–60 µs, then pulls low 60–240 µs to say it
/// is there; it takes the middle of the first and half the second.
pub const DS_PRESENCE_WAIT: f64 = 30e-6;
pub const DS_PRESENCE: f64 = 120e-6;
/// The part samples a write slot 15–60 µs after the host's falling edge: a
/// host that let go before 30 µs wrote a one.
pub const DS_SAMPLE: f64 = 30e-6;
/// Reading a zero, the part holds the line low from the host's falling edge
/// until well after the host samples it (15 µs in).
pub const DS_READ_HOLD: f64 = 30e-6;
/// A 12-bit conversion takes 625 ms here, and each bit fewer halves it. The
/// datasheet only gives maxima (750 ms at 12 bits); real parts finish well
/// inside them, and DallasTemperature's polling gives up at exactly 750 ms,
/// so a part as slow as the maximum would race the library's timeout.
pub const DS_CONVERT_12: f64 = 0.625;
/// Copying the scratchpad to EEPROM (tWR: typically 2 ms, at most 10 ms).
pub const DS_COPY: f64 = 2e-3;
/// The range it measures.
pub const DS_TEMPERATURE: (f64, f64) = (-55.0, 125.0);
/// The temperature register at power-up: +85 °C.
pub const DS_POWER_ON_RAW: i16 = 0x0550;
/// The EEPROM a new part comes with: TH 75 °C, TL 70 °C, 12 bits.
pub const DS_FACTORY_EEPROM: [u8; 3] = [0x4B, 0x46, 0x7F];
/// The largest serial number: six bytes.
pub const DS_MAX_SERIAL: u64 = 0xFFFF_FFFF_FFFF;

/// The 1-Wire CRC (Maxim application note 27): x⁸ + x⁵ + x⁴ + 1, shifted
/// out least significant bit first.
pub fn crc8(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in bytes {
        let mut b = byte;
        for _ in 0..8 {
            let mix = (crc ^ b) & 1;
            crc >>= 1;
            if mix != 0 {
                crc ^= 0x8C;
            }
            b >>= 1;
        }
    }
    crc
}

/// Where the part is in a 1-Wire transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OwPhase {
    /// Waiting for a reset.
    Idle,
    /// Taking in a ROM command.
    RomCommand,
    /// Taking in 64 bits of ROM to compare with its own.
    MatchRom,
    /// SEARCH ROM at ROM bit `bit`: sending the bit (`step` 0), then its
    /// complement (1), then taking the direction the host chose (2).
    Search { bit: u8, step: u8 },
    /// Taking in a function command.
    FunctionCommand,
    /// Taking in TH, TL and the configuration byte.
    WriteScratchpad,
    /// Sending the queued bits, then going on to the phase after them.
    Send,
    /// Read slots answer 0 until cycle `until` and 1 from then on: a
    /// conversion or an EEPROM copy under way, or the power-supply bit.
    Status { until: u64 },
}

/// A DS18B20 as a board's firmware meets it on DQ.
#[derive(Clone, Debug, PartialEq)]
pub struct Ds18b20 {
    /// What it measures, °C.
    pub temperature: f64,
    /// The six-byte serial number in its ROM.
    pub serial: u64,
    pub powered: bool,
    /// The scratchpad: temperature register, TH, TL, configuration.
    raw: i16,
    th: u8,
    tl: u8,
    config: u8,
    /// Scratchpad byte 6, which the datasheet calls reserved: 0Ch at
    /// power-up, and 10h less the register's low four bits after a
    /// conversion, as genuine parts do. DallasTemperature takes 0550h with
    /// 0Ch here for "no conversion since power-up" and reports that as a
    /// disconnected sensor, so a real conversion at 85 °C must not look so.
    byte6: u8,
    /// TH, TL and configuration as last copied to EEPROM.
    pub eeprom: [u8; 3],
    /// Whether the last conversion was outside TL..TH.
    alarm: bool,
    /// The cycle the conversion under way ends on.
    converting: Option<u64>,
    phase: OwPhase,
    after_send: OwPhase,
    rx: u64,
    rx_bits: u8,
    tx: std::collections::VecDeque<bool>,
    /// Where the rest of the line went low, on the board's clock.
    low_since: Option<u64>,
    /// The slot under way is one the part answers, not one it reads: where
    /// another part holds the line low for its zero, this slot ends late,
    /// and must not be taken for a zero the host wrote.
    read_slot: bool,
    /// Whether the part is pulling DQ low, and the changes to that it has
    /// coming.
    pulling: bool,
    pending: Vec<(u64, bool)>,
    /// Conversions finished, for the info panel.
    pub conversions: u32,
}

impl Ds18b20 {
    pub fn new(temperature: f64, serial: u64, eeprom: [u8; 3]) -> Self {
        let mut s = Ds18b20 {
            temperature: temperature.clamp(DS_TEMPERATURE.0, DS_TEMPERATURE.1),
            serial: serial.min(DS_MAX_SERIAL),
            powered: false,
            raw: DS_POWER_ON_RAW,
            th: 0,
            tl: 0,
            config: 0,
            byte6: 0,
            eeprom: [eeprom[0], eeprom[1], config_byte(eeprom[2])],
            alarm: false,
            converting: None,
            phase: OwPhase::Idle,
            after_send: OwPhase::Idle,
            rx: 0,
            rx_bits: 0,
            tx: std::collections::VecDeque::new(),
            low_since: None,
            read_slot: false,
            pulling: false,
            pending: Vec::new(),
            conversions: 0,
        };
        s.power_on();
        s
    }

    /// What a part holds when power comes: +85 °C in the temperature
    /// register and the EEPROM copied into the scratchpad.
    fn power_on(&mut self) {
        self.raw = DS_POWER_ON_RAW;
        self.byte6 = 0x0C;
        [self.th, self.tl, self.config] = self.eeprom;
        self.alarm = false;
        self.converting = None;
        self.phase = OwPhase::Idle;
        self.rx = 0;
        self.rx_bits = 0;
        self.tx.clear();
        self.low_since = None;
        self.read_slot = false;
        self.pulling = false;
        self.pending.clear();
    }

    /// Power came or went.
    pub fn set_powered(&mut self, powered: bool) {
        if !powered && self.powered {
            self.power_on();
        }
        self.powered = powered;
    }

    /// Family code, serial number least significant byte first, CRC.
    pub fn rom(&self) -> [u8; 8] {
        let mut rom = [0u8; 8];
        rom[0] = DS_FAMILY;
        for (i, b) in rom[1..7].iter_mut().enumerate() {
            *b = (self.serial >> (8 * i)) as u8;
        }
        rom[7] = crc8(&rom[..7]);
        rom
    }

    fn rom_bit(&self, i: u8) -> bool {
        self.rom()[i as usize / 8] & (1 << (i % 8)) != 0
    }

    /// 9 to 12 bits, from R1 and R0 of the configuration byte.
    pub fn resolution(&self) -> u8 {
        9 + ((self.config >> 5) & 3)
    }

    /// How long a conversion takes at the current resolution.
    pub fn conversion_time(&self) -> f64 {
        DS_CONVERT_12 / f64::from(1u32 << (12 - self.resolution()))
    }

    /// The temperature register a conversion now would give: sixteenths of
    /// a degree in two's complement, the bits below the resolution clear.
    pub fn measure(&self) -> i16 {
        let raw = (self.temperature * 16.0).round() as i16;
        raw & !((1i16 << (12 - self.resolution())) - 1)
    }

    /// The nine scratchpad bytes, the last one their CRC. Bytes 5 to 7 are
    /// reserved: FFh, the `byte6` field, 10h.
    pub fn scratchpad(&self) -> [u8; 9] {
        let [lo, hi] = self.raw.to_le_bytes();
        let mut s = [
            lo,
            hi,
            self.th,
            self.tl,
            self.config,
            0xFF,
            self.byte6,
            0x10,
            0,
        ];
        s[8] = crc8(&s[..8]);
        s
    }

    /// Finish a conversion due by `cycle`.
    fn finish(&mut self, cycle: u64) {
        if self.converting.is_some_and(|end| cycle >= end) {
            self.converting = None;
            self.raw = self.measure();
            self.byte6 = 0x10 - (self.raw & 0x0F) as u8;
            // The alarm compares the register's whole degrees with TH and TL.
            let whole = (self.raw >> 4) as i8;
            self.alarm = whole >= self.th as i8 || whole <= self.tl as i8;
            self.conversions += 1;
        }
    }

    fn enter(&mut self, phase: OwPhase) {
        self.phase = phase;
        self.rx = 0;
        self.rx_bits = 0;
    }

    fn send(&mut self, bytes: &[u8], then: OwPhase) {
        self.tx = bytes
            .iter()
            .flat_map(|&b| (0..8).map(move |i| b & (1 << i) != 0))
            .collect();
        self.after_send = then;
        self.enter(OwPhase::Send);
    }

    /// The rest of the line went low (`low`) or let go at `cycle`.
    fn heard(&mut self, low: bool, cycle: u64, hz: u64) {
        if !self.powered {
            return;
        }
        if low {
            // A line the part holds low has no falling edge to see.
            if self.pulling || self.low_since.is_some() {
                return;
            }
            self.low_since = Some(cycle);
            self.slot_opened(cycle, hz);
        } else if let Some(since) = self.low_since.take() {
            let width = (cycle - since) as f64 / hz as f64;
            if width >= DS_RESET_MIN {
                self.reset_pulse(cycle, hz);
            } else {
                self.slot_closed(width < DS_SAMPLE, cycle, hz);
            }
        }
    }

    /// A reset ended at `cycle`: answer with a presence pulse and wait for a
    /// ROM command. A conversion under way carries on.
    fn reset_pulse(&mut self, cycle: u64, hz: u64) {
        self.pulling = false;
        self.read_slot = false;
        self.tx.clear();
        self.enter(OwPhase::RomCommand);
        let start = cycle + cycles(DS_PRESENCE_WAIT, hz);
        self.pending = vec![(start, true), (start + cycles(DS_PRESENCE, hz), false)];
    }

    /// The host opened a time slot at `cycle`. In a read slot the part
    /// answers a zero by holding the line low.
    fn slot_opened(&mut self, cycle: u64, hz: u64) {
        let bit = match self.phase {
            OwPhase::Send => {
                let bit = self.tx.pop_front();
                if self.tx.is_empty() {
                    let then = self.after_send;
                    self.enter(then);
                }
                bit
            }
            OwPhase::Search { bit, step: 0 } => {
                self.phase = OwPhase::Search { bit, step: 1 };
                Some(self.rom_bit(bit))
            }
            OwPhase::Search { bit, step: 1 } => {
                self.phase = OwPhase::Search { bit, step: 2 };
                Some(!self.rom_bit(bit))
            }
            OwPhase::Status { until } => Some(cycle >= until),
            _ => None,
        };
        self.read_slot = bit.is_some();
        if bit == Some(false) {
            self.pulling = true;
            self.pending.push((cycle + cycles(DS_READ_HOLD, hz), false));
            self.pending.sort_by_key(|&(c, _)| c);
        }
    }

    /// The host closed a slot at `cycle` having written `bit`.
    fn slot_closed(&mut self, bit: bool, cycle: u64, hz: u64) {
        if std::mem::take(&mut self.read_slot) {
            return;
        }
        match self.phase {
            OwPhase::RomCommand
            | OwPhase::MatchRom
            | OwPhase::FunctionCommand
            | OwPhase::WriteScratchpad => {
                self.rx |= u64::from(bit) << self.rx_bits;
                self.rx_bits += 1;
                self.took_bit(cycle, hz);
            }
            OwPhase::Search { bit: i, step: 2 } => {
                // A part whose bit the host did not choose drops out until
                // the next reset.
                if bit != self.rom_bit(i) {
                    self.enter(OwPhase::Idle);
                } else if i == 63 {
                    self.enter(OwPhase::FunctionCommand);
                } else {
                    self.phase = OwPhase::Search {
                        bit: i + 1,
                        step: 0,
                    };
                }
            }
            _ => {}
        }
    }

    fn took_bit(&mut self, cycle: u64, hz: u64) {
        let n = self.rx_bits;
        match self.phase {
            OwPhase::RomCommand if n == 8 => self.rom_command(self.rx as u8),
            OwPhase::MatchRom if n == 64 => {
                if self.rx.to_le_bytes() == self.rom() {
                    self.enter(OwPhase::FunctionCommand);
                } else {
                    self.enter(OwPhase::Idle);
                }
            }
            OwPhase::FunctionCommand if n == 8 => self.function_command(self.rx as u8, cycle, hz),
            OwPhase::WriteScratchpad if n % 8 == 0 => {
                let byte = (self.rx >> (n - 8)) as u8;
                match n {
                    8 => self.th = byte,
                    16 => self.tl = byte,
                    _ => {
                        self.config = config_byte(byte);
                        self.enter(OwPhase::Idle);
                    }
                }
            }
            _ => {}
        }
    }

    fn rom_command(&mut self, command: u8) {
        match command {
            // READ ROM
            0x33 => self.send(&self.rom(), OwPhase::FunctionCommand),
            // SKIP ROM
            0xCC => self.enter(OwPhase::FunctionCommand),
            // MATCH ROM
            0x55 => self.enter(OwPhase::MatchRom),
            // SEARCH ROM, and ALARM SEARCH for a part whose alarm is set.
            0xF0 => self.enter(OwPhase::Search { bit: 0, step: 0 }),
            0xEC if self.alarm => self.enter(OwPhase::Search { bit: 0, step: 0 }),
            _ => self.enter(OwPhase::Idle),
        }
    }

    fn function_command(&mut self, command: u8, cycle: u64, hz: u64) {
        self.finish(cycle);
        match command {
            // CONVERT T
            0x44 => {
                let end = cycle + cycles(self.conversion_time(), hz);
                self.converting = Some(end);
                self.enter(OwPhase::Status { until: end });
            }
            // WRITE SCRATCHPAD
            0x4E => self.enter(OwPhase::WriteScratchpad),
            // READ SCRATCHPAD
            0xBE => self.send(&self.scratchpad(), OwPhase::Idle),
            // COPY SCRATCHPAD
            0x48 => {
                self.eeprom = [self.th, self.tl, self.config];
                self.enter(OwPhase::Status {
                    until: cycle + cycles(DS_COPY, hz),
                });
            }
            // RECALL E²: done at once.
            0xB8 => {
                [self.th, self.tl, self.config] = self.eeprom;
                self.enter(OwPhase::Status { until: cycle });
            }
            // READ POWER SUPPLY: a one, powered from VDD.
            0xB4 => self.enter(OwPhase::Status { until: cycle }),
            _ => self.enter(OwPhase::Idle),
        }
    }
}

/// Only R1 and R0 of the configuration byte can be written; bit 7 reads 0
/// and bits 4..0 read 1.
fn config_byte(v: u8) -> u8 {
    (v & 0x60) | 0x1F
}

const DS_POSTS: usize = 3;
const DS_GND: usize = 0;
const DS_DQ: usize = 1;
const DS_VCC: usize = 2;
const DS_LABELS: [&str; DS_POSTS] = ["GND", "DQ", "VCC"];
const DS_BODY_X: i32 = 16;
const DS_W: i32 = 80;
/// Room above GND for the name and below VCC for the reading, clear of the
/// pin labels.
const DS_TOP: i32 = -24;
const DS_H: i32 = 80;
/// About 1 mA converting, the module's pull-up on DQ, and the least supply
/// the part works on.
const DS_R_SUPPLY: f64 = 5000.0;
const DS_R_PULLUP: f64 = 4700.0;
const DS_MIN_SUPPLY: f64 = 3.0;

/// A serial number for a new part, from where it was placed, so that two
/// parts dropped on one bus answer a search as two.
fn default_serial(x: i32, y: i32) -> u64 {
    1 + (x.rem_euclid(4096) / 16 * 256 + y.rem_euclid(4096) / 16) as u64
}

/// A DS18B20 module — the sensor on a small board with its 4.7 kΩ pull-up
/// from DQ to VCC — on GND, DQ and VCC.
///
/// The pull-up is on the board because a released line has to read high
/// inside a run of the core: nothing drives it then, and a board reads the
/// last solved voltage for a wire nothing drives, which is low if the line
/// was low when the step ended. So the part reports `PullUp` while it lets
/// go, and stamps the resistor, too.
pub struct Ds18b20Elm {
    base: Base,
    ds: Ds18b20,
    /// The source pulling DQ low.
    vs: i32,
    out_current: f64,
    gnd: f64,
}

impl Ds18b20Elm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with_state(x, y, 22.0, default_serial(x, y), DS_FACTORY_EEPROM)
    }

    fn with_state(x: i32, y: i32, temperature: f64, serial: u64, eeprom: [u8; 3]) -> Self {
        let mut e = Ds18b20Elm {
            base: Base::at(x, y),
            ds: Ds18b20::new(temperature, serial, eeprom),
            vs: -1,
            out_current: 0.0,
            gnd: 0.0,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let temperature = toks.next_f64().unwrap_or(22.0);
        let serial = toks
            .next_f64()
            .filter(|s| s.is_finite() && *s >= 0.0)
            .map_or(default_serial(x1, y1), |s| s as u64);
        let mut eeprom = DS_FACTORY_EEPROM;
        for b in &mut eeprom {
            if let Some(v) = toks.next_i32() {
                *b = v as u8;
            }
        }
        let mut e = Ds18b20Elm::with_state(x1, y1, temperature, serial, eeprom);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn ds(&self) -> &Ds18b20 {
        &self.ds
    }

    fn post_point(&self, n: usize) -> Point {
        Point {
            x: self.base.x,
            y: self.base.y + n as i32 * PITCH,
        }
    }
}

impl PinDevice for Ds18b20Elm {
    fn device_nodes(&self) -> Vec<NodeRef> {
        vec![self.base.nodes[DS_DQ]]
    }

    fn pin_driven(&mut self, _pin: usize, drive: PinDrive, cycle: u64, hz: u64) {
        self.ds.heard(drive == PinDrive::Low, cycle, hz);
    }

    fn next_change(&self) -> Option<u64> {
        self.ds.pending.first().map(|&(c, _)| c)
    }

    fn advance_to(&mut self, cycle: u64) {
        let s = &mut self.ds;
        let due = s.pending.iter().take_while(|&&(c, _)| c <= cycle).count();
        if let Some(&(_, low)) = s.pending[..due].last() {
            s.pulling = low;
        }
        s.pending.drain(..due);
        s.finish(cycle);
    }

    /// Low while the part pulls; otherwise the module's pull-up.
    fn pin_output(&self, _pin: usize) -> PinDrive {
        match (self.ds.powered, self.ds.pulling) {
            (false, _) => PinDrive::Released,
            (true, true) => PinDrive::Low,
            (true, false) => PinDrive::PullUp,
        }
    }
}

impl Elm for Ds18b20Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Ds18b20
    }
    fn dump_type(&self) -> i32 {
        DS18B20_DUMP_TYPE
    }
    fn dump(&self) -> String {
        let [th, tl, config] = self.ds.eeprom;
        format!(
            "{} {} {} {th} {tl} {config}",
            self.dump_base(),
            self.ds.temperature,
            self.ds.serial
        )
    }
    fn post_count(&self) -> usize {
        DS_POSTS
    }
    fn post(&self, n: usize) -> Point {
        self.post_point(n.min(DS_POSTS - 1))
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
        self.base.point2 = self.post_point(DS_POSTS - 1);
        self.base.x2 = x + DS_BODY_X + DS_W;
        self.base.y2 = y + (DS_POSTS as i32 - 1) * PITCH;
        self.set_bbox(x, y + DS_TOP, x + DS_BODY_X + DS_W, y + DS_TOP + DS_H);
    }

    fn set_voltage_source(&mut self, _j: usize, vs: i32) {
        self.vs = vs;
    }

    fn set_current(&mut self, vn: i32, c: f64) {
        if vn == self.vs {
            self.out_current = c;
        }
    }

    /// DQ and VCC are joined by the module's pull-up.
    fn connection(&self, n1: usize, n2: usize) -> bool {
        matches!((n1, n2), (DS_DQ, DS_VCC) | (DS_VCC, DS_DQ))
    }

    fn has_ground_connection(&self, n: usize) -> bool {
        n == DS_DQ
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        let v = &self.base.volts;
        let pullup = (v[DS_VCC] - v[DS_DQ]) / DS_R_PULLUP;
        let supply = (v[DS_VCC] - v[DS_GND]) / DS_R_SUPPLY;
        match n {
            DS_DQ => self.out_current + pullup,
            DS_VCC => -pullup - supply,
            DS_GND => supply,
            _ => 0.0,
        }
    }

    fn stamp(&mut self, st: &mut State) {
        let n = &self.base.nodes;
        st.stamp_resistor(n[DS_VCC], n[DS_GND], DS_R_SUPPLY);
        st.stamp_resistor(n[DS_DQ], n[DS_VCC], DS_R_PULLUP);
        if self.vs >= 0 {
            let internal = n[DS_POSTS];
            st.stamp_voltage_source_dynamic(0, internal, self.vs as usize);
            st.stamp_non_linear(internal);
            st.stamp_non_linear(n[DS_DQ]);
        }
    }

    /// Open drain against the pull-up: DQ is pulled to GND or let go.
    fn do_step(&mut self, st: &mut State) {
        if self.vs < 0 {
            return;
        }
        let r = match self.pin_output(0) {
            PinDrive::Low => R_OUT,
            _ => R_OFF,
        };
        let internal = self.base.nodes[DS_POSTS];
        st.update_voltage_source(0, internal, self.vs as usize, self.gnd);
        st.stamp_resistor(internal, self.base.nodes[DS_DQ], r);
    }

    fn step_finished(&mut self, _st: &mut State) {
        self.gnd = self.base.volts[DS_GND];
        let powered = self.base.volts[DS_VCC] - self.gnd > DS_MIN_SUPPLY;
        self.ds.set_powered(powered);
    }

    fn reset(&mut self) {
        let (t, serial, eeprom) = (self.ds.temperature, self.ds.serial, self.ds.eeprom);
        self.ds = Ds18b20::new(t, serial, eeprom);
        self.out_current = 0.0;
        self.base.volts.fill(0.0);
    }

    fn pin_device(&mut self) -> Option<&mut dyn PinDevice> {
        Some(self)
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        arr[0] = "DS18B20 temperature sensor".to_string();
        arr[1] = format!("temperature = {} °C", self.ds.temperature);
        arr[2] = format!("resolution = {} bits", self.ds.resolution());
        arr[3] = format!(
            "ROM = {}",
            self.ds
                .rom()
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<String>()
        );
        arr[4] = if self.ds.powered {
            format!("conversions = {}", self.ds.conversions)
        } else {
            "unpowered".to_string()
        };
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::text("Temperature (°C)", self.ds.temperature)),
            1 => Some(
                EditInfo::text("Serial number", self.ds.serial as f64).with_dimensionless(true),
            ),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if !ei.value.is_finite() {
            return;
        }
        match n {
            0 => self.ds.temperature = ei.value.clamp(DS_TEMPERATURE.0, DS_TEMPERATURE.1),
            1 => self.ds.serial = ei.value.round().clamp(0.0, DS_MAX_SERIAL as f64) as u64,
            _ => {}
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let (x, y) = (self.base.x, self.base.y);
        let body_x = x + DS_BODY_X;
        let body_y = y + DS_TOP;

        for n in 0..DS_POSTS {
            let p = self.post_point(n);
            let c = ctx.voltage_color(self.base.volts[n], hl);
            d.set_color(&c);
            crate::elm::draw_thick_line(d, p, Point { x: body_x, y: p.y });
        }

        // The module board, and the sensor in its TO-92 case on the right.
        d.set_color(&Color::rgb(24, 84, 150));
        d.fill_rect(body_x, body_y, DS_W, DS_H);
        let edge = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&edge);
        d.draw_rect(body_x, body_y, DS_W, DS_H);
        let (cx, cy) = (body_x + 58, body_y + 16);
        d.set_color(&Color::rgb(30, 30, 30));
        d.fill_rect(cx - 12, cy + 12, 24, 20);
        d.fill_oval(cx - 12, cy, 24, 24);
        d.set_color(&Color::rgb(190, 190, 195));
        for dx in [-8, 0, 8] {
            d.fill_rect(cx + dx - 1, cy + 32, 2, 8);
        }

        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        d.set_font(8.0, false);
        for (n, label) in DS_LABELS.iter().enumerate() {
            let p = self.post_point(n);
            d.draw_string(label, body_x + 3, p.y + 3);
        }
        d.set_font(9.0, false);
        d.draw_string("DS18B20", body_x + 3, body_y + 11);
        let text = format!("{} °C", self.ds.temperature);
        d.draw_string(&text, body_x + 3, body_y + DS_H - 5);
        for n in 0..DS_POSTS {
            crate::elm::draw_post(d, self.post_point(n), &white);
        }
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

/// Type codes this module builds.
pub const OWNED_TYPES: &[i32] = &[HCSR04_DUMP_TYPE, DHT22_DUMP_TYPE, DS18B20_DUMP_TYPE];

/// Class names this module's `construct_element` builds, listed for menus.
pub const OWNED_CLASSES: &[&str] = &["Hcsr04Elm", "Dht22Elm", "Ds18b20Elm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        HCSR04_DUMP_TYPE => Some(ElmKind::Hcsr04),
        DHT22_DUMP_TYPE => Some(ElmKind::Dht22),
        DS18B20_DUMP_TYPE => Some(ElmKind::Ds18b20),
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
        "Ds18b20Elm" => Some(Box::new(Ds18b20Elm::new(x1, y1))),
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
        DS18B20_DUMP_TYPE => Some(Box::new(Ds18b20Elm::undump(x1, y1, x2, y2, f, toks)?)),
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

    // -----------------------------------------------------------------------
    // DS18B20
    // -----------------------------------------------------------------------

    use crate::pin_device::Wiring;

    /// A 1-Wire host on board pin 0 (node 10), timed as OneWire 2.3.8 does
    /// it, talking to the parts through the same [`Wiring`] a board uses.
    struct Host<'a> {
        w: Wiring,
        parts: Vec<&'a mut dyn PinDevice>,
        now: u64,
    }

    impl<'a> Host<'a> {
        fn new(parts: Vec<&'a mut dyn PinDevice>) -> Self {
            let w = Wiring::new(&[10], &parts, |n| n).expect("on the bus");
            let mut h = Host { w, parts, now: 0 };
            h.drive(PinDrive::Released);
            h
        }

        fn drive(&mut self, d: PinDrive) {
            self.w.board_drove(&mut self.parts, 0, d, self.now, HZ);
            self.w.settle(&mut self.parts, self.now, HZ);
        }

        fn wait(&mut self, us: f64) {
            let end = self.now + (us * 16.0).round() as u64;
            while let Some(c) = self.w.next_change(&self.parts).filter(|&c| c <= end) {
                self.now = c.max(self.now);
                self.w.settle(&mut self.parts, self.now, HZ);
            }
            self.now = end;
            self.w.settle(&mut self.parts, self.now, HZ);
        }

        /// The line as the board reads it; nothing pulling it up reads low.
        fn line(&self) -> bool {
            self.w.level(&self.parts, 0, false)
        }

        fn reset(&mut self) -> bool {
            // OneWire first waits for the line to be high.
            if !self.line() {
                return false;
            }
            self.drive(PinDrive::Low);
            self.wait(480.0);
            self.drive(PinDrive::Released);
            self.wait(70.0);
            let present = !self.line();
            self.wait(410.0);
            present
        }

        fn write_bit(&mut self, bit: bool) {
            self.drive(PinDrive::Low);
            let (low, high) = if bit { (10.0, 55.0) } else { (65.0, 5.0) };
            self.wait(low);
            self.drive(PinDrive::High);
            self.wait(high);
        }

        fn write(&mut self, bytes: &[u8]) {
            for &b in bytes {
                for i in 0..8 {
                    self.write_bit(b & (1 << i) != 0);
                }
            }
            self.drive(PinDrive::Released);
        }

        fn read_bit(&mut self) -> bool {
            self.drive(PinDrive::Low);
            self.wait(3.0);
            self.drive(PinDrive::Released);
            self.wait(10.0);
            let r = self.line();
            self.wait(53.0);
            r
        }

        fn read(&mut self, n: usize) -> Vec<u8> {
            (0..n)
                .map(|_| (0..8).fold(0u8, |b, i| b | (u8::from(self.read_bit()) << i)))
                .collect()
        }

        /// One pass of the search in Maxim application note 187 (as
        /// OneWire::search does it) with ROM command `command`: the ROM
        /// found and the last bit where it took the 0 branch, or `None`
        /// when nobody answered.
        fn search(&mut self, command: u8, last: u8, prev: [u8; 8]) -> Option<([u8; 8], u8)> {
            if !self.reset() {
                return None;
            }
            self.write(&[command]);
            let mut rom = [0u8; 8];
            let mut last_zero = 0;
            for n in 1..=64u8 {
                let (bit, cmp) = (self.read_bit(), self.read_bit());
                let dir = match (bit, cmp) {
                    (true, true) => return None,
                    (b, c) if b != c => b,
                    _ if n < last => prev[(n as usize - 1) / 8] & (1 << ((n - 1) % 8)) != 0,
                    _ => n == last,
                };
                if !dir {
                    if bit == cmp {
                        last_zero = n;
                    }
                } else {
                    rom[(n as usize - 1) / 8] |= 1 << ((n - 1) % 8);
                }
                self.write_bit(dir);
            }
            self.drive(PinDrive::Released);
            Some((rom, last_zero))
        }
    }

    /// A powered part with DQ on node 10.
    fn sensor(temperature: f64, serial: u64) -> Ds18b20Elm {
        let mut e = unpowered_sensor();
        e.ds = Ds18b20::new(temperature, serial, DS_FACTORY_EEPROM);
        e.ds.set_powered(true);
        e
    }

    fn unpowered_sensor() -> Ds18b20Elm {
        let mut e = Ds18b20Elm::new(0, 0);
        e.base.nodes = vec![1, 10, 2, 3];
        e
    }

    #[test]
    fn the_rom_crc_is_the_one_in_maxims_application_note() {
        // Application note 27's worked example: family 02h, serial
        // 00 00 00 01 B8 1C, CRC A2h. Bytes go in least significant first.
        assert_eq!(crc8(&[0x02, 0x1C, 0xB8, 0x01, 0x00, 0x00, 0x00]), 0xA2);
        // A block followed by its CRC checks to zero.
        assert_eq!(crc8(&[0x02, 0x1C, 0xB8, 0x01, 0x00, 0x00, 0x00, 0xA2]), 0);
        let rom = Ds18b20::new(20.0, 0x0000_01B8_1C00, DS_FACTORY_EEPROM).rom();
        assert_eq!(&rom[..7], &[0x28, 0x00, 0x1C, 0xB8, 0x01, 0x00, 0x00]);
        assert_eq!(crc8(&rom), 0);
    }

    #[test]
    fn the_temperature_register_follows_the_datasheets_table() {
        // DS18B20 datasheet, Table 1 (12 bits).
        for (t, raw) in [
            (125.0, 0x07D0u16),
            (85.0, 0x0550),
            (25.0625, 0x0191),
            (10.125, 0x00A2),
            (0.5, 0x0008),
            (0.0, 0x0000),
            (-0.5, 0xFFF8),
            (-10.125, 0xFF5E),
            (-25.0625, 0xFE6F),
            (-55.0, 0xFC90),
        ] {
            let s = Ds18b20::new(t, 1, DS_FACTORY_EEPROM);
            assert_eq!(s.measure() as u16, raw, "{t} °C");
        }
        // Fewer bits leave the low ones clear: 25.4375 °C is 0x0197.
        for (config, raw, ms) in [
            (0x7F, 0x0197, 625.0),
            (0x5F, 0x0196, 312.5),
            (0x3F, 0x0194, 156.25),
            (0x1F, 0x0190, 78.125),
        ] {
            let s = Ds18b20::new(25.4375, 1, [0x4B, 0x46, config]);
            assert_eq!(s.measure(), raw, "config {config:#x}");
            assert!((s.conversion_time() * 1e3 - ms).abs() < 1e-9);
        }
    }

    #[test]
    fn a_reset_is_answered_with_presence_and_read_rom_gives_the_rom() {
        let mut e = sensor(20.0, 0x12_3456);
        let rom = e.ds.rom();
        let mut h = Host::new(vec![&mut e]);
        assert!(h.line(), "the module's pull-up holds an idle line high");
        assert!(h.reset(), "presence");
        h.write(&[0x33]);
        assert_eq!(h.read(8), rom);
        assert_eq!(rom[..4], [0x28, 0x56, 0x34, 0x12]);

        // Without a supply nothing answers, and nothing pulls the line up.
        let mut e = unpowered_sensor();
        let mut h = Host::new(vec![&mut e]);
        assert!(!h.line());
        assert!(!h.reset());
    }

    #[test]
    fn the_scratchpad_after_power_up_is_85_degrees_and_the_eeprom() {
        let mut e = sensor(20.0, 1);
        let mut h = Host::new(vec![&mut e]);
        assert!(h.reset());
        h.write(&[0xCC, 0xBE]);
        let pad = h.read(9);
        assert_eq!(pad[..8], [0x50, 0x05, 0x4B, 0x46, 0x7F, 0xFF, 0x0C, 0x10]);
        assert_eq!(crc8(&pad), 0, "the ninth byte is the CRC of the eight");
        // Reading past the ninth byte gets ones: nobody pulls the line.
        assert_eq!(h.read(1), [0xFF]);
    }

    #[test]
    fn a_conversion_reads_busy_for_its_time_then_fills_the_register() {
        let mut e = sensor(-10.125, 1);
        let mut h = Host::new(vec![&mut e]);
        // Nine bits, TH 30 °C, TL -5 °C, copied to EEPROM.
        assert!(h.reset());
        h.write(&[0xCC, 0x4E, 30, 0xFB, 0x1F]);
        assert!(h.reset());
        h.write(&[0xCC, 0x48]);
        h.wait(3000.0);
        assert!(h.reset());
        // The conversion starts where the last bit of 44h ends, 5 µs before
        // the host finishes writing it; nine bits take 78.125 ms.
        h.write(&[0xCC, 0x44]);
        assert!(!h.read_bit(), "busy");
        h.wait(77_900.0);
        assert!(!h.read_bit(), "busy just before 78.125 ms");
        h.wait(200.0);
        assert!(h.read_bit(), "done");
        assert!(h.reset());
        h.write(&[0xCC, 0xBE]);
        let pad = h.read(9);
        // -10.125 °C is 0xFF5E; at nine bits the low three bits go: 0xFF58.
        assert_eq!(pad[..5], [0x58, 0xFF, 30, 0xFB, 0x1F]);
        // Byte 6 is no longer the power-up 0Ch: 10h less the low nibble 8.
        assert_eq!(pad[6], 0x08);
        assert_eq!(crc8(&pad), 0);
        drop(h);
        assert_eq!(e.ds.eeprom, [30, 0xFB, 0x1F]);
        assert_eq!(e.ds.conversions, 1);
        assert!(e.ds.alarm, "-10 °C is below TL");
    }

    #[test]
    fn match_rom_picks_one_part_and_read_power_supply_says_vdd() {
        let mut a = sensor(20.0, 1);
        let mut b = sensor(20.0, 2);
        let rom_b = b.ds.rom();
        let mut h = Host::new(vec![&mut a, &mut b]);
        // Both answer presence together; the wired-AND line is one pulse.
        assert!(h.reset());
        h.write(&[0x55]);
        h.write(&rom_b);
        h.write(&[0x4E, 1, 2, 0x3F]);
        // A ROM nobody has: nobody answers READ SCRATCHPAD.
        assert!(h.reset());
        h.write(&[0x55, 0x28, 9, 9, 9, 9, 9, 9, 0, 0xBE]);
        assert_eq!(h.read(2), [0xFF, 0xFF]);
        assert!(h.reset());
        h.write(&[0xCC, 0xB4]);
        assert!(h.read_bit(), "externally powered");
        drop(h);
        assert_eq!((b.ds.th, b.ds.tl, b.ds.config), (1, 2, 0x3F));
        assert_eq!((a.ds.th, a.ds.tl, a.ds.config), (0x4B, 0x46, 0x7F));
    }

    #[test]
    fn a_search_finds_two_parts_on_one_bus_lowest_branch_first() {
        // Serials 1 and 2 first differ in ROM bit 8 (bit 0 of the serial):
        // the search takes the 0 branch first, which is serial 2.
        let mut a = sensor(20.0, 1);
        let mut b = sensor(20.0, 2);
        let (rom_a, rom_b) = (a.ds.rom(), b.ds.rom());
        let mut h = Host::new(vec![&mut a, &mut b]);
        let (first, last) = h.search(0xF0, 0, [0; 8]).expect("a part");
        assert_eq!(first, rom_b);
        assert_eq!(last, 9, "the discrepancy at bit 9 (counting from 1)");
        let (second, last) = h.search(0xF0, last, first).expect("another");
        assert_eq!(second, rom_a);
        assert_eq!(last, 0, "no 0 branch left: that was the last part");

        // After a conversion at 100 °C and 72 °C, only the part above TH
        // (75 °C) answers ALARM SEARCH.
        drop(h);
        a.ds.temperature = 100.0;
        b.ds.temperature = 72.0;
        let mut h = Host::new(vec![&mut a, &mut b]);
        assert!(h.reset());
        h.write(&[0xCC, 0x44]);
        h.wait(700_000.0);
        let (hot, last) = h.search(0xEC, 0, [0; 8]).expect("the hot one");
        assert_eq!((hot, last), (rom_a, 0));
    }

    #[test]
    fn the_ds18b20_keeps_its_reading_serial_and_eeprom_in_the_file() {
        let e = registry::construct_element("Ds18b20Elm", 0, 0).expect("constructible");
        assert_eq!(e.kind(), ElmKind::Ds18b20);
        assert!(registry::is_ported(DS18B20_DUMP_TYPE));
        assert_eq!(
            registry::kind_for_type(DS18B20_DUMP_TYPE),
            Some(ElmKind::Ds18b20)
        );
        assert!(ALL_KINDS.contains(&ElmKind::Ds18b20));
        assert!(is_a(ElmKind::Ds18b20, ElmKind::CircuitElm));
        // A part placed at (0, 0) gets serial 1; one at (32, 48) another.
        assert_eq!(e.dump(), "234 0 0 96 32 0 22 1 75 70 127");
        assert_eq!(Ds18b20Elm::new(32, 48).ds().serial, 1 + 2 * 256 + 3);

        let mut e = Ds18b20Elm::new(0, 0);
        let mut st = State::default();
        let mut t = e.edit_info(0).unwrap();
        t.value = 200.0;
        e.set_edit_value(0, &t, &mut st);
        let mut s = e.edit_info(1).unwrap();
        s.value = 4660.0;
        e.set_edit_value(1, &s, &mut st);
        assert_eq!(e.dump(), "234 0 0 96 32 0 125 4660 75 70 127");
        let mut toks = Tokens::new("-3.5 77 1 2 31");
        let e = Ds18b20Elm::undump(0, 0, 96, 32, 0, &mut toks).unwrap();
        assert_eq!(e.ds().temperature, -3.5);
        assert_eq!(e.ds().serial, 77);
        assert_eq!(e.ds().eeprom, [1, 2, 0x1F]);
        assert_eq!(e.ds().resolution(), 9);
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! I²C devices with a register file: the DS3231 real-time clock and the
//! MPU-6050 accelerometer and gyroscope.
//!
//! CircuitJS1 has neither; these are additions for the microcontroller
//! boards, modelled on the Maxim DS3231 datasheet (rev. 10) and InvenSense's
//! "MPU-6000/MPU-6050 Register Map and Descriptions" (rev. 4.2), not ports.
//! Both sit on the transaction-level bus ([`crate::i2c`]) with a device
//! model ([`I2cTarget`]): the first byte written after the address sets the
//! register pointer, later bytes land in registers, reads come from the
//! pointer, and the pointer moves on with every byte. The bus's snapshot
//! drives a copy of the model while the board runs, so a sketch that writes a
//! register number — or wakes the sensor, or changes its range — and reads
//! straight after is answered as the chip would answer.
//!
//! Readings are the device's as of the start of each timestep. The clock
//! runs on the simulation's time; the motion sensor reports the values set
//! in its edit dialog, scaled by the full-scale range the sketch chose.

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::{Base, EditInfo, Elm, ElmKind, Point};
use crate::i2c::{I2cEvent, I2cSeat, I2cTarget, RegisterPointer};
use crate::models::ModelStore;
use crate::parse::Tokens;
use crate::sim::State;

/// Next free after the Arduino Nano (245).
pub const DS3231_DUMP_TYPE: i32 = 246;
pub const MPU6050_DUMP_TYPE: i32 = 247;

const PITCH: i32 = 16;
/// About 1 mA from the supply, the least it works on, and the bus inputs'
/// leakage, so an unwired module does not float.
const R_SUPPLY: f64 = 5000.0;
const MIN_SUPPLY: f64 = 2.3;
const R_INPUT: f64 = 1e8;
const THRESHOLD: f64 = 1.5;

/// The pins every module here starts with.
const GND: usize = 0;
const VCC: usize = 1;
const SDA: usize = 2;
const SCL: usize = 3;

fn bcd(v: u32) -> u8 {
    (((v / 10) << 4) | (v % 10)) as u8
}

fn from_bcd(b: u8) -> u32 {
    (b >> 4) as u32 * 10 + (b & 0x0F) as u32
}

/// Days from 1970-01-01 to the civil date `y`-`m`-`d` (Howard Hinnant's
/// `days_from_civil`, exact for the proleptic Gregorian calendar).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of `days` after 1970-01-01, as (year, month, day).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// A moment as the calendar fields a clock chip keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl DateTime {
    /// Seconds since 1970-01-01 00:00:00.
    pub fn to_seconds(self) -> i64 {
        days_from_civil(self.year, self.month, self.day) * 86_400
            + (self.hour * 3600 + self.minute * 60 + self.second) as i64
    }

    pub fn from_seconds(s: i64) -> Self {
        let (year, month, day) = civil_from_days(s.div_euclid(86_400));
        let rest = s.rem_euclid(86_400) as u32;
        DateTime {
            year,
            month,
            day,
            hour: rest / 3600,
            minute: rest / 60 % 60,
            second: rest % 60,
        }
    }

    /// 1 (Sunday) to 7, the DS3231's day register as the Arduino libraries
    /// use it.
    pub fn weekday(self) -> u32 {
        // 1970-01-01 was a Thursday.
        (days_from_civil(self.year, self.month, self.day) + 4).rem_euclid(7) as u32 + 1
    }
}

/// An I²C module's supply draw, and a leak to ground on every input — the
/// bus pins and any after them — so an unwired module does not float.
fn stamp_bus(base: &Base, posts: usize, st: &mut State) {
    let n = &base.nodes;
    st.stamp_resistor(n[VCC], n[GND], R_SUPPLY);
    for p in SDA..posts {
        st.stamp_resistor(n[p], n[GND], R_INPUT);
    }
}

/// Take a step's traffic into the device model and hand the bus a copy of
/// it for the next run.
fn serve<T: I2cTarget + Clone + 'static>(model: &mut T, seat: Option<I2cSeat>, st: &mut State) {
    let Some(seat) = seat else {
        return;
    };
    for ev in st.i2c.take_inbox(seat) {
        model.event(&ev);
    }
    st.i2c.set_target(seat, Box::new(model.clone()));
}

/// Draw a module: a board with a title and its pins labelled down the left.
#[allow(clippy::too_many_arguments)] // the drawing's parts, all of them needed
fn draw_module(
    base: &Base,
    labels: &[&str],
    width: i32,
    colour: Color,
    title: &str,
    lines: &[String],
    d: &mut DisplayList,
    ctx: &mut DrawCtx,
) {
    let hl = ctx.needs_highlight(base.selected);
    let (x, y) = (base.x, base.y);
    let h = (labels.len() as i32 + 1) * PITCH;
    for n in 0..labels.len() {
        let p = Point {
            x,
            y: y + n as i32 * PITCH,
        };
        let c = ctx.voltage_color(base.volts[n], hl);
        d.set_color(&c);
        crate::elm::draw_thick_line(d, p, Point { x: x + 16, y: p.y });
    }
    d.set_color(&colour);
    d.fill_rect(x + 16, y - PITCH / 2, width, h);
    let edge = if hl {
        ctx.s.select_color.clone()
    } else {
        ctx.s.light_gray_color.clone()
    };
    d.set_color(&edge);
    d.draw_rect(x + 16, y - PITCH / 2, width, h);
    let white = ctx.s.white_color.clone();
    d.set_color(&white);
    d.set_font(8.0, false);
    for (n, label) in labels.iter().enumerate() {
        let p = Point {
            x,
            y: y + n as i32 * PITCH,
        };
        d.draw_string(label, x + 19, p.y + 3);
        crate::elm::draw_post(d, p, &white);
    }
    d.set_font(10.0, true);
    d.draw_string(title, x + 52, y + 4);
    d.set_font(9.0, false);
    for (i, line) in lines.iter().enumerate() {
        d.draw_string(line, x + 52, y + 18 + 12 * i as i32);
    }
}

/// Where the n-th post of a module anchored at `base` is.
fn post_at(base: &Base, n: usize) -> Point {
    Point {
        x: base.x,
        y: base.y + n as i32 * PITCH,
    }
}

// ---------------------------------------------------------------------------
// DS3231
// ---------------------------------------------------------------------------

const RTC_ADDR: u8 = 0x68;
/// Registers 0x00 (seconds) to 0x12 (temperature, low byte).
const RTC_REGS: usize = 0x13;
const RTC_CONTROL: usize = 0x0E;
const RTC_STATUS: usize = 0x0F;
const RTC_TEMP_MSB: usize = 0x11;

const RTC_POSTS: usize = 4;
const RTC_LABELS: [&str; RTC_POSTS] = ["GND", "VCC", "SDA", "SCL"];
const RTC_W: i32 = 112;

/// Default start: what the clock shows at simulation time 0.
const DEFAULT_START: DateTime = DateTime {
    year: 2026,
    month: 1,
    day: 1,
    hour: 12,
    minute: 0,
    second: 0,
};

/// The DS3231 itself: its registers, its time and its pointer.
#[derive(Clone, Debug)]
pub struct Ds3231 {
    /// Every register a sketch can write, as last written; the time and the
    /// temperature are computed.
    regs: [u8; RTC_REGS],
    pointer: RegisterPointer,
    /// Seconds since 1970 at simulation time 0.
    epoch: f64,
    /// The chip's temperature, °C.
    temperature: f64,
    /// Simulation time as of the last step.
    t: f64,
    powered: bool,
}

impl Ds3231 {
    fn new(epoch: f64, temperature: f64) -> Self {
        let mut regs = [0u8; RTC_REGS];
        // Oscillator on, square wave and alarms off, INTCN set (datasheet:
        // control 0x1C at power-up); the oscillator-stop flag set.
        regs[RTC_CONTROL] = 0x1C;
        regs[RTC_STATUS] = 0x88;
        Ds3231 {
            regs,
            pointer: RegisterPointer::default(),
            epoch,
            temperature,
            t: 0.0,
            powered: false,
        }
    }

    /// The time the clock shows now.
    pub fn now(&self) -> DateTime {
        DateTime::from_seconds((self.epoch + self.t).floor() as i64)
    }

    /// The registers as a master reads them now.
    fn view(&self) -> [u8; RTC_REGS] {
        let mut r = self.regs;
        let now = self.now();
        r[0] = bcd(now.second);
        r[1] = bcd(now.minute);
        r[2] = bcd(now.hour); // 24-hour mode
        r[3] = now.weekday() as u8;
        r[4] = bcd(now.day);
        let century = if now.year >= 2100 { 0x80 } else { 0 };
        r[5] = bcd(now.month) | century;
        r[6] = bcd((now.year.rem_euclid(100)) as u32);
        // Temperature in quarter degrees: the high byte is the whole part in
        // two's complement, the top two bits of the low byte the fraction.
        let q = (self.temperature * 4.0).round() as i32;
        r[RTC_TEMP_MSB] = (q >> 2) as u8;
        r[RTC_TEMP_MSB + 1] = ((q & 3) << 6) as u8;
        r
    }

    /// A sketch wrote `v` to register `reg`.
    fn write(&mut self, reg: u8, v: u8) {
        let reg = reg as usize;
        if reg <= 6 {
            let mut d = self.now();
            match reg {
                0 => d.second = from_bcd(v & 0x7F).min(59),
                1 => d.minute = from_bcd(v & 0x7F).min(59),
                2 => {
                    // 12-hour mode (bit 6) is read back as 24-hour.
                    d.hour = if v & 0x40 != 0 {
                        let h = from_bcd(v & 0x1F) % 12;
                        h + if v & 0x20 != 0 { 12 } else { 0 }
                    } else {
                        from_bcd(v & 0x3F).min(23)
                    };
                }
                3 => {} // the weekday follows the date
                4 => d.day = from_bcd(v & 0x3F).clamp(1, 31),
                5 => {
                    d.month = from_bcd(v & 0x1F).clamp(1, 12);
                    let century = if v & 0x80 != 0 { 2100 } else { 2000 };
                    d.year = century + d.year.rem_euclid(100);
                }
                _ => {
                    let century = if d.year >= 2100 { 2100 } else { 2000 };
                    d.year = century + from_bcd(v) as i64;
                }
            }
            // Writing the seconds restarts the second: the next tick is a
            // whole second away (datasheet: "the countdown chain is reset").
            let frac = if reg == 0 {
                0.0
            } else {
                (self.epoch + self.t).fract()
            };
            self.epoch = d.to_seconds() as f64 + frac - self.t;
        } else if reg == RTC_STATUS {
            // OSF is cleared by writing 0 to it; the busy bit is read-only.
            self.regs[RTC_STATUS] = (self.regs[RTC_STATUS] & v & 0x80) | (v & 0x0B);
        } else if reg < RTC_TEMP_MSB {
            self.regs[reg] = v;
        }
    }
}

impl I2cTarget for Ds3231 {
    fn event(&mut self, ev: &I2cEvent) {
        if let Some((reg, v)) = self.pointer.follow(ev, RTC_REGS) {
            if self.powered {
                self.write(reg, v);
            }
        }
    }

    fn read(&mut self) -> u8 {
        let byte = self.view()[self.pointer.ptr as usize % RTC_REGS];
        self.event(&I2cEvent::Read { byte, ack: true });
        byte
    }

    fn box_clone(&self) -> Box<dyn I2cTarget> {
        Box::new(self.clone())
    }
}

/// A DS3231 real-time clock module: GND, VCC, SDA and SCL down its left
/// edge, at address 0x68. Its time is the start set in the edit dialog plus
/// the simulation's time, until a sketch sets it.
pub struct Ds3231Elm {
    base: Base,
    seat: Option<I2cSeat>,
    rtc: Ds3231,
}

impl Ds3231Elm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, DEFAULT_START.to_seconds() as f64, 25.0)
    }

    fn with(x: i32, y: i32, epoch: f64, temperature: f64) -> Self {
        let mut e = Ds3231Elm {
            base: Base::at(x, y),
            seat: None,
            rtc: Ds3231::new(epoch, temperature),
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let epoch = toks.next_f64().unwrap_or(DEFAULT_START.to_seconds() as f64);
        let temperature = toks.next_f64().unwrap_or(25.0);
        let mut e = Ds3231Elm::with(x1, y1, epoch, temperature);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }
}

impl Elm for Ds3231Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Ds3231
    }
    fn dump_type(&self) -> i32 {
        DS3231_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.dump_base(),
            self.rtc.epoch,
            self.rtc.temperature
        )
    }
    fn post_count(&self) -> usize {
        RTC_POSTS
    }
    fn post(&self, n: usize) -> Point {
        post_at(&self.base, n.min(RTC_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = post_at(&self.base, 0);
        self.base.point2 = post_at(&self.base, RTC_POSTS - 1);
        self.base.x2 = x + 16 + RTC_W;
        self.base.y2 = y + (RTC_POSTS as i32 - 1) * PITCH;
        self.set_bbox(
            x,
            y - PITCH / 2,
            x + 16 + RTC_W,
            y + (RTC_POSTS as i32 + 1) * PITCH - PITCH / 2,
        );
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        stamp_bus(&self.base, RTC_POSTS, st);
    }

    fn start_iteration(&mut self, st: &mut State) {
        self.seat = st
            .i2c
            .attach(self.base.nodes[SDA], self.base.nodes[SCL], RTC_ADDR);
    }

    fn step_finished(&mut self, st: &mut State) {
        self.rtc.t = st.t;
        self.rtc.powered = self.base.volts[VCC] - self.base.volts[GND] > MIN_SUPPLY;
        serve(&mut self.rtc, self.seat, st);
    }

    fn reset(&mut self) {
        self.rtc.pointer = RegisterPointer::default();
        self.rtc.t = 0.0;
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        let n = self.rtc.now();
        arr[0] = "DS3231 RTC".to_string();
        arr[1] = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            n.year, n.month, n.day, n.hour, n.minute, n.second
        );
        arr[2] = format!("T = {:.2} °C", self.rtc.temperature);
        if !self.rtc.powered {
            arr[3] = "unpowered".to_string();
        }
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        // The start time: what the clock shows at simulation time 0.
        let s = DateTime::from_seconds(self.rtc.epoch.floor() as i64);
        let field = |name: &str, v: f64| {
            Some(
                EditInfo::text(name, v)
                    .with_dimensionless(true)
                    .with_no_sliders(true),
            )
        };
        match n {
            0 => field("Start year", s.year as f64),
            1 => field("Start month", s.month as f64),
            2 => field("Start day", s.day as f64),
            3 => field("Start hour", s.hour as f64),
            4 => field("Start minute", s.minute as f64),
            5 => field("Start second", s.second as f64),
            6 => Some(EditInfo::text("Temperature (°C)", self.rtc.temperature)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if !ei.value.is_finite() {
            return;
        }
        if n == 6 {
            self.rtc.temperature = ei.value.clamp(-40.0, 85.0);
            return;
        }
        let mut s = DateTime::from_seconds(self.rtc.epoch.floor() as i64);
        let v = ei.value.round() as i64;
        match n {
            0 => s.year = v.clamp(2000, 2199),
            1 => s.month = v.clamp(1, 12) as u32,
            2 => s.day = v.clamp(1, 31) as u32,
            3 => s.hour = v.clamp(0, 23) as u32,
            4 => s.minute = v.clamp(0, 59) as u32,
            5 => s.second = v.clamp(0, 59) as u32,
            _ => return,
        }
        self.rtc.epoch = s.to_seconds() as f64;
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let n = self.rtc.now();
        let lines = [
            format!("{:02}:{:02}:{:02}", n.hour, n.minute, n.second),
            format!("{:04}-{:02}-{:02}", n.year, n.month, n.day),
        ];
        draw_module(
            &self.base,
            &RTC_LABELS,
            RTC_W,
            Color::rgb(20, 80, 150),
            "DS3231",
            &lines,
            d,
            ctx,
        );
    }
}

// ---------------------------------------------------------------------------
// MPU-6050
// ---------------------------------------------------------------------------

const MPU_REGS: usize = 0x76;
const GYRO_CONFIG: usize = 0x1B;
const ACCEL_CONFIG: usize = 0x1C;
const ACCEL_XOUT_H: usize = 0x3B;
const PWR_MGMT_1: usize = 0x6B;
const WHO_AM_I: usize = 0x75;
/// PWR_MGMT_1: DEVICE_RESET and SLEEP.
const DEVICE_RESET: u8 = 0x80;
const SLEEP: u8 = 0x40;

const MPU_POSTS: usize = 5;
const AD0: usize = 4;
const MPU_LABELS: [&str; MPU_POSTS] = ["GND", "VCC", "SDA", "SCL", "AD0"];
const MPU_W: i32 = 120;

fn mpu_reset_regs() -> [u8; MPU_REGS] {
    let mut r = [0u8; MPU_REGS];
    // The register map's reset values: asleep, and its own address.
    r[PWR_MGMT_1] = SLEEP;
    r[WHO_AM_I] = 0x68;
    r
}

/// The MPU-6050 itself: its registers, its pointer and what it senses.
#[derive(Clone, Debug)]
pub struct Mpu6050 {
    regs: [u8; MPU_REGS],
    pointer: RegisterPointer,
    /// Acceleration in g and angular rate in °/s, x, y, z.
    accel: [f64; 3],
    gyro: [f64; 3],
    temperature: f64,
    powered: bool,
}

impl Mpu6050 {
    fn new(accel: [f64; 3], gyro: [f64; 3], temperature: f64) -> Self {
        Mpu6050 {
            regs: mpu_reset_regs(),
            pointer: RegisterPointer::default(),
            accel,
            gyro,
            temperature,
            powered: false,
        }
    }

    /// Counts per g for the full-scale range ACCEL_CONFIG selects: ±2, 4, 8
    /// or 16 g.
    fn accel_lsb(&self) -> f64 {
        16384.0 / (1 << ((self.regs[ACCEL_CONFIG] >> 3) & 3)) as f64
    }

    /// Counts per °/s for GYRO_CONFIG's range: ±250, 500, 1000 or 2000 °/s.
    fn gyro_lsb(&self) -> f64 {
        131.0 / (1 << ((self.regs[GYRO_CONFIG] >> 3) & 3)) as f64
    }

    pub fn asleep(&self) -> bool {
        self.regs[PWR_MGMT_1] & SLEEP != 0
    }

    /// The registers as a master reads them now. Asleep, the data registers
    /// hold what they last sampled, which after a reset is zero.
    fn view(&self) -> [u8; MPU_REGS] {
        let mut r = self.regs;
        if !self.asleep() {
            let counts = |v: f64| (v.round().clamp(-32768.0, 32767.0) as i16).to_be_bytes();
            let mut at = ACCEL_XOUT_H;
            for &a in &self.accel {
                r[at..at + 2].copy_from_slice(&counts(a * self.accel_lsb()));
                at += 2;
            }
            r[at..at + 2].copy_from_slice(&counts((self.temperature - 36.53) * 340.0));
            at += 2;
            for &g in &self.gyro {
                r[at..at + 2].copy_from_slice(&counts(g * self.gyro_lsb()));
                at += 2;
            }
        }
        r
    }

    fn write(&mut self, reg: u8, v: u8) {
        let reg = reg as usize;
        match reg {
            PWR_MGMT_1 if v & DEVICE_RESET != 0 => self.regs = mpu_reset_regs(),
            WHO_AM_I => {}
            // The data registers are read-only.
            r if (ACCEL_XOUT_H..ACCEL_XOUT_H + 14).contains(&r) => {}
            r if r < MPU_REGS => self.regs[r] = v,
            _ => {}
        }
    }
}

impl I2cTarget for Mpu6050 {
    fn event(&mut self, ev: &I2cEvent) {
        if let Some((reg, v)) = self.pointer.follow(ev, MPU_REGS) {
            if self.powered {
                self.write(reg, v);
            }
        }
    }

    fn read(&mut self) -> u8 {
        let byte = self.view()[self.pointer.ptr as usize % MPU_REGS];
        self.event(&I2cEvent::Read { byte, ack: true });
        byte
    }

    fn box_clone(&self) -> Box<dyn I2cTarget> {
        Box::new(self.clone())
    }
}

/// An MPU-6050 module (GY-521): GND, VCC, SDA, SCL and AD0 down its left
/// edge, at 0x68, or 0x69 with AD0 high. It reports the acceleration,
/// angular rate and temperature set in its edit dialog.
pub struct Mpu6050Elm {
    base: Base,
    seat: Option<I2cSeat>,
    mpu: Mpu6050,
    /// AD0 as last seen.
    ad0: bool,
}

impl Mpu6050Elm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, [0.0, 0.0, 1.0], [0.0; 3], 25.0)
    }

    fn with(x: i32, y: i32, accel: [f64; 3], gyro: [f64; 3], temperature: f64) -> Self {
        let mut e = Mpu6050Elm {
            base: Base::at(x, y),
            seat: None,
            mpu: Mpu6050::new(accel, gyro, temperature),
            ad0: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let mut v = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 25.0];
        for slot in &mut v {
            match toks.next_f64() {
                Some(x) => *slot = x,
                None => break,
            }
        }
        let mut e = Mpu6050Elm::with(x1, y1, [v[0], v[1], v[2]], [v[3], v[4], v[5]], v[6]);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    fn address(&self) -> u8 {
        0x68 | self.ad0 as u8
    }
}

impl Elm for Mpu6050Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Mpu6050
    }
    fn dump_type(&self) -> i32 {
        MPU6050_DUMP_TYPE
    }
    fn dump(&self) -> String {
        let m = &self.mpu;
        format!(
            "{} {} {} {} {} {} {} {}",
            self.dump_base(),
            m.accel[0],
            m.accel[1],
            m.accel[2],
            m.gyro[0],
            m.gyro[1],
            m.gyro[2],
            m.temperature
        )
    }
    fn post_count(&self) -> usize {
        MPU_POSTS
    }
    fn post(&self, n: usize) -> Point {
        post_at(&self.base, n.min(MPU_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = post_at(&self.base, 0);
        self.base.point2 = post_at(&self.base, MPU_POSTS - 1);
        self.base.x2 = x + 16 + MPU_W;
        self.base.y2 = y + (MPU_POSTS as i32 - 1) * PITCH;
        self.set_bbox(
            x,
            y - PITCH / 2,
            x + 16 + MPU_W,
            y + (MPU_POSTS as i32 + 1) * PITCH - PITCH / 2,
        );
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        stamp_bus(&self.base, MPU_POSTS, st);
    }

    fn step_finished(&mut self, st: &mut State) {
        let gnd = self.base.volts[GND];
        self.mpu.powered = self.base.volts[VCC] - gnd > MIN_SUPPLY;
        // The address follows AD0 as this step solved it. Attaching here
        // rather than in `start_iteration` is still in time for the boards,
        // which run after every element's `step_finished`, and it means the
        // very first step already answers at the right address.
        self.ad0 = self.base.volts[AD0] - gnd > THRESHOLD;
        self.seat = st
            .i2c
            .attach(self.base.nodes[SDA], self.base.nodes[SCL], self.address());
        serve(&mut self.mpu, self.seat, st);
    }

    fn reset(&mut self) {
        self.mpu.regs = mpu_reset_regs();
        self.mpu.pointer = RegisterPointer::default();
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        let m = &self.mpu;
        arr[0] = format!("MPU-6050 at {:#04x}", self.address());
        arr[1] = format!(
            "a = {:.2} {:.2} {:.2} g",
            m.accel[0], m.accel[1], m.accel[2]
        );
        arr[2] = format!("ω = {:.1} {:.1} {:.1} °/s", m.gyro[0], m.gyro[1], m.gyro[2]);
        arr[3] = format!("T = {:.1} °C", m.temperature);
        arr[4] = if m.asleep() { "asleep" } else { "awake" }.to_string();
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        let m = &self.mpu;
        let v = match n {
            0..=2 => m.accel[n],
            3..=5 => m.gyro[n - 3],
            6 => m.temperature,
            _ => return None,
        };
        let name = [
            "Acceleration X (g)",
            "Acceleration Y (g)",
            "Acceleration Z (g)",
            "Rotation X (°/s)",
            "Rotation Y (°/s)",
            "Rotation Z (°/s)",
            "Temperature (°C)",
        ][n];
        Some(EditInfo::text(name, v))
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if !ei.value.is_finite() {
            return;
        }
        let m = &mut self.mpu;
        match n {
            0..=2 => m.accel[n] = ei.value.clamp(-16.0, 16.0),
            3..=5 => m.gyro[n - 3] = ei.value.clamp(-2000.0, 2000.0),
            6 => m.temperature = ei.value.clamp(-40.0, 85.0),
            _ => {}
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let m = &self.mpu;
        let lines = [
            format!("a {:.1} {:.1} {:.1}", m.accel[0], m.accel[1], m.accel[2]),
            format!("ω {:.0} {:.0} {:.0}", m.gyro[0], m.gyro[1], m.gyro[2]),
        ];
        draw_module(
            &self.base,
            &MPU_LABELS,
            MPU_W,
            Color::rgb(30, 90, 160),
            "MPU-6050",
            &lines,
            d,
            ctx,
        );
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

pub const OWNED_TYPES: &[i32] = &[DS3231_DUMP_TYPE, MPU6050_DUMP_TYPE];
pub const OWNED_CLASSES: &[&str] = &["Ds3231Elm", "Mpu6050Elm"];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        DS3231_DUMP_TYPE => Some(ElmKind::Ds3231),
        MPU6050_DUMP_TYPE => Some(ElmKind::Mpu6050),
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
        "Ds3231Elm" => Some(Box::new(Ds3231Elm::new(x1, y1))),
        "Mpu6050Elm" => Some(Box::new(Mpu6050Elm::new(x1, y1))),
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
        DS3231_DUMP_TYPE => Some(Box::new(Ds3231Elm::undump(x1, y1, x2, y2, f, toks)?)),
        MPU6050_DUMP_TYPE => Some(Box::new(Mpu6050Elm::undump(x1, y1, x2, y2, f, toks)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, registry, ALL_KINDS};

    #[test]
    fn calendar_arithmetic_round_trips_and_knows_the_weekday() {
        let d = DateTime {
            year: 2024,
            month: 2,
            day: 29,
            hour: 23,
            minute: 59,
            second: 59,
        };
        assert_eq!(DateTime::from_seconds(d.to_seconds()), d);
        // The next second is 1 March.
        let next = DateTime::from_seconds(d.to_seconds() + 1);
        assert_eq!((next.month, next.day, next.hour), (3, 1, 0));
        // 2026-10-01 is a Thursday: 5 in the DS3231's Sunday-is-1 count.
        let oct = DateTime {
            year: 2026,
            month: 10,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        };
        assert_eq!(oct.weekday(), 5);
        assert_eq!(days_from_civil(1970, 1, 1), 0);
    }

    #[test]
    fn the_clock_registers_are_bcd_of_the_start_plus_simulation_time() {
        let mut c = Ds3231::new(DEFAULT_START.to_seconds() as f64, 25.0);
        c.t = 3725.5; // 1 h 2 min 5.5 s after 2026-01-01 12:00:00
        let r = c.view();
        assert_eq!(&r[0..7], &[0x05, 0x02, 0x13, 5, 0x01, 0x01, 0x26]);
        // 25 °C: 0x19 and no quarter.
        assert_eq!((r[0x11], r[0x12]), (25, 0));
        c.temperature = -3.25;
        let r = c.view();
        assert_eq!((r[0x11], r[0x12]), (0xFC, 0xC0), "−3.25 = −4 + 0.75");
    }

    #[test]
    fn writing_the_time_registers_sets_the_clock() {
        let mut c = Ds3231::new(DEFAULT_START.to_seconds() as f64, 25.0);
        c.t = 10.25;
        for (reg, v) in [
            (6, 0x30),
            (5, 0x02),
            (4, 0x28),
            (2, 0x23),
            (1, 0x59),
            (0, 0x58),
        ] {
            c.write(reg, v);
        }
        assert_eq!(
            c.now(),
            DateTime {
                year: 2030,
                month: 2,
                day: 28,
                hour: 23,
                minute: 59,
                second: 58
            }
        );
        // Two seconds later it is 1 March.
        c.t += 2.0;
        assert_eq!((c.now().month, c.now().day, c.now().second), (3, 1, 0));
    }

    #[test]
    fn a_time_written_through_the_bus_reads_back_at_once() {
        let mut c = Ds3231::new(0.0, 25.0);
        c.powered = true;
        let addressed = |read| I2cEvent::Addressed {
            addr: RTC_ADDR,
            read,
            ack: true,
        };
        for ev in [
            addressed(false),
            I2cEvent::Written(0),
            I2cEvent::Written(0x45),
            I2cEvent::Written(0x30),
            I2cEvent::Stopped,
            addressed(false),
            I2cEvent::Written(0),
            addressed(true),
        ] {
            c.event(&ev);
        }
        assert_eq!((c.read(), c.read()), (0x45, 0x30));
    }

    #[test]
    fn the_mpu_is_asleep_after_reset_and_scales_by_its_range() {
        let mut m = Mpu6050::new([0.5, -1.0, 1.0], [250.0, 0.0, -125.0], 36.53);
        let r = m.view();
        assert_eq!(r[WHO_AM_I], 0x68);
        assert_eq!(r[PWR_MGMT_1], SLEEP);
        assert!(r[ACCEL_XOUT_H..ACCEL_XOUT_H + 14].iter().all(|&b| b == 0));
        m.write(PWR_MGMT_1 as u8, 0);
        let r = m.view();
        let word = |i: usize| i16::from_be_bytes([r[i], r[i + 1]]);
        // ±2 g: 16384 counts a g; ±250 °/s: 131 counts a °/s.
        assert_eq!(word(0x3B), 8192);
        assert_eq!(word(0x3D), -16384);
        assert_eq!(word(0x3F), 16384);
        assert_eq!(word(0x41), 0, "36.53 °C is zero counts");
        assert_eq!(word(0x43), 32750);
        assert_eq!(word(0x47), -16375);
        // ±8 g quarters the counts.
        m.write(ACCEL_CONFIG as u8, 2 << 3);
        assert_eq!(i16::from_be_bytes([m.view()[0x3F], m.view()[0x40]]), 4096);
        // DEVICE_RESET puts it back to sleep with the defaults.
        m.write(PWR_MGMT_1 as u8, DEVICE_RESET);
        assert_eq!(m.view()[PWR_MGMT_1], SLEEP);
        assert_eq!(m.view()[ACCEL_CONFIG], 0);
    }

    #[test]
    fn they_are_their_own_kinds_reached_by_menu_and_file() {
        for (class, tint, kind) in [
            ("Ds3231Elm", DS3231_DUMP_TYPE, ElmKind::Ds3231),
            ("Mpu6050Elm", MPU6050_DUMP_TYPE, ElmKind::Mpu6050),
        ] {
            let e = registry::construct_element(class, 0, 0).expect("constructible");
            assert_eq!(e.kind(), kind);
            assert!(registry::is_ported(tint));
            assert_eq!(registry::kind_for_type(tint), Some(kind));
            assert!(ALL_KINDS.contains(&kind));
            assert!(is_a(kind, ElmKind::CircuitElm));
            // What is written comes back.
            let line = e.dump();
            let tail = line.splitn(7, ' ').nth(6).unwrap_or("");
            let mut toks = Tokens::new(tail);
            let (x2, y2) = (e.base().x2, e.base().y2);
            let again = create_ce(
                tint,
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
}

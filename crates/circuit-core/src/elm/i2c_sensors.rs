// SPDX-License-Identifier: GPL-2.0-or-later
//! I²C sensors with a device model: the DS3231 and DS1307 real-time clocks, the
//! MPU-6050 accelerometer and gyroscope and the BMP280 pressure sensor,
//! which have register files, and the BH1750 light sensor, which takes
//! opcodes instead.
//!
//! CircuitJS1 has none of them; these are additions for the microcontroller
//! boards, modelled on the Maxim DS3231 datasheet (rev. 10), InvenSense's
//! "MPU-6000/MPU-6050 Register Map and Descriptions" (rev. 4.2), Bosch
//! Sensortec's BMP280 datasheet (BST-BMP280-DS001) and ROHM's BH1750FVI
//! datasheet, not ports.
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
// DS1307
// ---------------------------------------------------------------------------

/// Next free after the 28BYJ-48 stepper.
pub const DS1307_DUMP_TYPE: i32 = 257;

/// Registers 0x00 (seconds) to 0x07 (control), then 56 bytes of RAM; the
/// pointer wraps from 0x3F to 0x00.
const DS1307_REGS: usize = 0x40;
const DS1307_CONTROL: usize = 0x07;
/// Clock halt: bit 7 of the seconds register.
const CH: u8 = 0x80;

/// The DS1307 itself (Maxim DS1307 datasheet, rev. 100208): the time, its
/// clock-halt bit, the day-of-week counter, the control register and the
/// RAM, and the register pointer.
#[derive(Clone, Debug)]
pub struct Ds1307 {
    /// Seconds since 1970 at simulation time 0, while the clock runs.
    epoch: f64,
    /// The time it stopped at, while the oscillator is halted.
    halted: Option<f64>,
    /// The day register counts 1..7 at midnight from whatever was written
    /// last, independent of the date: kept as its offset from the date's
    /// own weekday.
    dow_offset: i64,
    control: u8,
    ram: [u8; DS1307_REGS - 8],
    pointer: RegisterPointer,
    t: f64,
    powered: bool,
}

impl Ds1307 {
    fn new(epoch: f64, running: bool) -> Self {
        Ds1307 {
            epoch,
            halted: (!running).then_some(epoch),
            dow_offset: 0,
            // OUT set, square wave off: the datasheet's power-on state.
            control: 0x03,
            ram: [0; DS1307_REGS - 8],
            pointer: RegisterPointer::default(),
            t: 0.0,
            powered: false,
        }
    }

    /// Seconds since 1970 the clock shows now, with the fraction.
    fn seconds(&self) -> f64 {
        self.halted.unwrap_or(self.epoch + self.t)
    }

    pub fn now(&self) -> DateTime {
        DateTime::from_seconds(self.seconds().floor() as i64)
    }

    pub fn running(&self) -> bool {
        self.halted.is_none()
    }

    fn weekday(&self) -> u32 {
        let own = i64::from(self.now().weekday()) - 1;
        ((own + self.dow_offset).rem_euclid(7) + 1) as u32
    }

    fn view(&self, reg: usize) -> u8 {
        let now = self.now();
        match reg {
            0 => bcd(now.second) | if self.running() { 0 } else { CH },
            1 => bcd(now.minute),
            2 => bcd(now.hour), // 24-hour mode
            3 => self.weekday() as u8,
            4 => bcd(now.day),
            5 => bcd(now.month),
            6 => bcd(now.year.rem_euclid(100) as u32),
            DS1307_CONTROL => self.control,
            r => self.ram[r - 8],
        }
    }

    /// Set the time to `d`, keeping `frac` of a second, running or not.
    fn set_time(&mut self, d: DateTime, frac: f64) {
        let s = d.to_seconds() as f64 + frac;
        match self.halted {
            Some(_) => self.halted = Some(s),
            None => self.epoch = s - self.t,
        }
    }

    fn write(&mut self, reg: u8, v: u8) {
        let reg = reg as usize;
        if reg <= 6 {
            let weekday = self.weekday();
            let mut d = self.now();
            match reg {
                0 => d.second = from_bcd(v & 0x7F).min(59),
                1 => d.minute = from_bcd(v & 0x7F).min(59),
                2 => {
                    d.hour = if v & 0x40 != 0 {
                        let h = from_bcd(v & 0x1F) % 12;
                        h + if v & 0x20 != 0 { 12 } else { 0 }
                    } else {
                        from_bcd(v & 0x3F).min(23)
                    };
                }
                3 => {}
                4 => d.day = from_bcd(v & 0x3F).clamp(1, 31),
                5 => d.month = from_bcd(v & 0x1F).clamp(1, 12),
                _ => d.year = 2000 + from_bcd(v) as i64,
            }
            // Writing the seconds restarts the second.
            let frac = if reg == 0 {
                0.0
            } else {
                self.seconds().fract()
            };
            self.set_time(d, frac);
            if reg == 0 {
                match (v & CH != 0, self.halted) {
                    (true, None) => self.halted = Some(self.seconds()),
                    (false, Some(s)) => {
                        self.epoch = s - self.t;
                        self.halted = None;
                    }
                    _ => {}
                }
            }
            // The day counter keeps its own value unless it is written.
            let want = if reg == 3 {
                i64::from(v & 7).clamp(1, 7)
            } else {
                i64::from(weekday)
            };
            let own = i64::from(self.now().weekday());
            self.dow_offset = want - own;
        } else if reg == DS1307_CONTROL {
            self.control = v & 0x93;
        } else {
            self.ram[reg - 8] = v;
        }
    }
}

impl I2cTarget for Ds1307 {
    fn event(&mut self, ev: &I2cEvent) {
        if let Some((reg, v)) = self.pointer.follow(ev, DS1307_REGS) {
            if self.powered {
                self.write(reg, v);
            }
        }
    }

    fn read(&mut self) -> u8 {
        let byte = self.view(self.pointer.ptr as usize % DS1307_REGS);
        self.event(&I2cEvent::Read { byte, ack: true });
        byte
    }

    fn box_clone(&self) -> Box<dyn I2cTarget> {
        Box::new(self.clone())
    }
}

/// A DS1307 real-time clock module (the "Tiny RTC"): GND, VCC, SDA and SCL
/// down its left edge, at address 0x68. Its time is the start set in the
/// edit dialog plus the simulation's time; the dialog also says whether the
/// oscillator starts running or halted, as a new chip's does.
pub struct Ds1307Elm {
    base: Base,
    seat: Option<I2cSeat>,
    rtc: Ds1307,
    /// Whether the clock runs at simulation time 0 (the saved setting).
    start_running: bool,
    start: f64,
}

impl Ds1307Elm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, DEFAULT_START.to_seconds() as f64, true)
    }

    fn with(x: i32, y: i32, start: f64, running: bool) -> Self {
        let mut e = Ds1307Elm {
            base: Base::at(x, y),
            seat: None,
            rtc: Ds1307::new(start, running),
            start_running: running,
            start,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let start = toks.next_f64().unwrap_or(DEFAULT_START.to_seconds() as f64);
        let running = toks.next_i32().unwrap_or(1) != 0;
        let mut e = Ds1307Elm::with(x1, y1, start, running);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    pub fn rtc(&self) -> &Ds1307 {
        &self.rtc
    }
}

impl Elm for Ds1307Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Ds1307
    }
    fn dump_type(&self) -> i32 {
        DS1307_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.dump_base(),
            self.start,
            u8::from(self.start_running)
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
        self.rtc = Ds1307::new(self.start, self.start_running);
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        let n = self.rtc.now();
        arr[0] = "DS1307 RTC".to_string();
        arr[1] = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            n.year, n.month, n.day, n.hour, n.minute, n.second
        );
        arr[2] = if self.rtc.running() {
            "running".to_string()
        } else {
            "halted (CH set)".to_string()
        };
        if !self.rtc.powered {
            arr[3] = "unpowered".to_string();
        }
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        let s = DateTime::from_seconds(self.start.floor() as i64);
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
            6 => Some(EditInfo::choice(
                "At power-up the clock is",
                vec!["Running".into(), "Halted (a new chip)".into()],
                i32::from(!self.start_running),
            )),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 6 {
            self.start_running = ei.selected() == 0;
            self.rtc = Ds1307::new(self.start, self.start_running);
            return;
        }
        if !ei.value.is_finite() {
            return;
        }
        let mut s = DateTime::from_seconds(self.start.floor() as i64);
        let v = ei.value.round() as i64;
        match n {
            0 => s.year = v.clamp(2000, 2099),
            1 => s.month = v.clamp(1, 12) as u32,
            2 => s.day = v.clamp(1, 31) as u32,
            3 => s.hour = v.clamp(0, 23) as u32,
            4 => s.minute = v.clamp(0, 59) as u32,
            5 => s.second = v.clamp(0, 59) as u32,
            _ => return,
        }
        self.start = s.to_seconds() as f64;
        self.rtc = Ds1307::new(self.start, self.start_running);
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
            Color::rgb(30, 110, 60),
            "DS1307",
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
// BMP280
// ---------------------------------------------------------------------------

/// The BMP280 module, from the second batch of parts (248–252).
pub const BMP280_DUMP_TYPE: i32 = 251;

const BMP_CALIB: u8 = 0x88;
const BMP_ID: u8 = 0xD0;
const BMP_RESET: u8 = 0xE0;
const BMP_STATUS: u8 = 0xF3;
const BMP_CTRL_MEAS: u8 = 0xF4;
const BMP_CONFIG: u8 = 0xF5;
const BMP_DATA: u8 = 0xF7;
/// The chip id the datasheet gives for the BMP280.
pub const BMP280_CHIP_ID: u8 = 0x58;
/// What 0xE0 must be written with to reset the chip.
const BMP_RESET_WORD: u8 = 0xB6;
/// A raw reading of a skipped measurement, and the data registers' reset
/// value.
const BMP_SKIPPED: u32 = 0x80000;
/// Standby times between measurements in normal mode, by `t_sb`, in s.
const BMP_STANDBY: [f64; 8] = [0.0005, 0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0];
/// The ranges the datasheet gives the sensor: −40…85 °C, 300…1100 hPa.
pub const BMP_TEMPERATURE: (f64, f64) = (-40.0, 85.0);
pub const BMP_PRESSURE: (f64, f64) = (300.0, 1100.0);

/// The trimming parameters a BMP280 carries in its NVM, as the datasheet
/// names them (section 3.11.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bmp280Calibration {
    pub t1: u16,
    pub t2: i16,
    pub t3: i16,
    pub p1: u16,
    pub p2: i16,
    pub p3: i16,
    pub p4: i16,
    pub p5: i16,
    pub p6: i16,
    pub p7: i16,
    pub p8: i16,
    pub p9: i16,
}

/// The trimming values of the datasheet's worked example (section 3.12),
/// which every simulated BMP280 carries.
pub const BMP280_EXAMPLE_CALIBRATION: Bmp280Calibration = Bmp280Calibration {
    t1: 27504,
    t2: 26435,
    t3: -1000,
    p1: 36477,
    p2: -10685,
    p3: 3024,
    p4: 2855,
    p5: 140,
    p6: -7,
    p7: 15500,
    p8: -14600,
    p9: 6000,
};

impl Bmp280Calibration {
    /// Registers 0x88..0x9F: each parameter little-endian, in order.
    pub fn bytes(&self) -> [u8; 24] {
        let words = [
            self.t1,
            self.t2 as u16,
            self.t3 as u16,
            self.p1,
            self.p2 as u16,
            self.p3 as u16,
            self.p4 as u16,
            self.p5 as u16,
            self.p6 as u16,
            self.p7 as u16,
            self.p8 as u16,
            self.p9 as u16,
        ];
        let mut out = [0u8; 24];
        for (i, w) in words.iter().enumerate() {
            out[2 * i..2 * i + 2].copy_from_slice(&w.to_le_bytes());
        }
        out
    }

    /// The datasheet's `bmp280_compensate_T_int32` (section 3.11.3): the
    /// temperature in hundredths of a degree, and `t_fine`, which the
    /// pressure formula takes. 32-bit arithmetic as in C.
    pub fn compensate_t(&self, adc_t: i32) -> (i32, i32) {
        let t1 = self.t1 as i32;
        let t2 = self.t2 as i32;
        let t3 = self.t3 as i32;
        let var1 = ((adc_t >> 3) - (t1 << 1)).wrapping_mul(t2) >> 11;
        let d = (adc_t >> 4) - t1;
        let var2 = (d.wrapping_mul(d) >> 12).wrapping_mul(t3) >> 14;
        let t_fine = var1.wrapping_add(var2);
        ((t_fine.wrapping_mul(5) + 128) >> 8, t_fine)
    }

    /// The datasheet's `bmp280_compensate_P_int32`: the pressure in Pa.
    pub fn compensate_p(&self, adc_p: i32, t_fine: i32) -> u32 {
        let p1 = self.p1 as i32;
        let (p2, p3, p4, p5) = (
            self.p2 as i32,
            self.p3 as i32,
            self.p4 as i32,
            self.p5 as i32,
        );
        let (p6, p7, p8, p9) = (
            self.p6 as i32,
            self.p7 as i32,
            self.p8 as i32,
            self.p9 as i32,
        );
        let mut var1 = (t_fine >> 1) - 64000;
        let sq = (var1 >> 2).wrapping_mul(var1 >> 2);
        let mut var2 = (sq >> 11).wrapping_mul(p6);
        var2 = var2.wrapping_add(var1.wrapping_mul(p5) << 1);
        var2 = (var2 >> 2).wrapping_add(p4 << 16);
        var1 = ((p3.wrapping_mul(sq >> 13) >> 3).wrapping_add(p2.wrapping_mul(var1) >> 1)) >> 18;
        var1 = (32768 + var1).wrapping_mul(p1) >> 15;
        if var1 == 0 {
            return 0;
        }
        let mut p = (1_048_576i32.wrapping_sub(adc_p) as u32)
            .wrapping_sub((var2 >> 12) as u32)
            .wrapping_mul(3125);
        if p < 0x8000_0000 {
            p = (p << 1) / var1 as u32;
        } else {
            p = (p / var1 as u32) * 2;
        }
        let var1 = p9.wrapping_mul(((p >> 3).wrapping_mul(p >> 3) >> 13) as i32) >> 12;
        let var2 = ((p >> 2) as i32).wrapping_mul(p8) >> 13;
        (p as i32).wrapping_add((var1 + var2 + p7) >> 4) as u32
    }
}

/// The raw value, among `0, step, 2·step, …` below 2²⁰, whose output under
/// `f` is nearest `target`, taking the smaller raw value on a tie. `f` must
/// rise (or, with `rising` false, fall) with its argument, as both
/// compensation formulas do over the sensor's range.
fn nearest_raw(step: u32, f: impl Fn(i32) -> i64, target: i64, rising: bool) -> u32 {
    let n = (1u32 << 20) / step;
    let past = |i: u32| {
        let v = f((i * step) as i32);
        if rising {
            v >= target
        } else {
            v <= target
        }
    };
    // The first index at or past the target.
    let (mut lo, mut hi) = (0u32, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if past(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let at = lo.min(n - 1);
    let err = |i: u32| (f((i * step) as i32) - target).abs();
    if at > 0 && err(at - 1) <= err(at) {
        (at - 1) * step
    } else {
        at * step
    }
}

/// How many samples an `osrs_t`/`osrs_p` field averages: 0 (skipped), 1,
/// 2, 4, 8 or 16.
fn bmp_oversampling(field: u8) -> u32 {
    match field & 7 {
        0 => 0,
        f @ 1..=4 => 1 << (f - 1),
        _ => 16,
    }
}

/// The step between raw values at an oversampling field: 16 bits at ×1, one
/// more bit for each doubling, 20 bits from ×16 up (datasheet tables 4 and 5).
fn bmp_raw_step(field: u8) -> u32 {
    match field & 7 {
        0 => 1,
        f @ 1..=4 => 1 << (5 - f),
        _ => 1,
    }
}

/// The BMP280 itself: its registers, its measurements and its pointer.
#[derive(Clone, Debug)]
pub struct Bmp280 {
    pub calibration: Bmp280Calibration,
    ctrl_meas: u8,
    config: u8,
    /// The six data registers as last measured.
    data: [u8; 6],
    /// The register pointer, and whether the next byte written is a register
    /// address (writes come as address and data pairs).
    ptr: u8,
    expect_reg: bool,
    /// What it senses: °C and hPa.
    pub temperature: f64,
    pub pressure: f64,
    /// Simulation time as of the last step.
    t: f64,
    /// A forced measurement under way ends at this time.
    forced_end: Option<f64>,
    /// Normal mode began at this time, and this many measurements have been
    /// taken in it.
    normal_start: Option<f64>,
    normal_done: u64,
    /// Measurements taken, forced or normal.
    pub measurements: u64,
    powered: bool,
}

impl Bmp280 {
    pub fn new(temperature: f64, pressure: f64) -> Self {
        Bmp280 {
            calibration: BMP280_EXAMPLE_CALIBRATION,
            ctrl_meas: 0,
            config: 0,
            data: Self::reset_data(),
            ptr: 0,
            expect_reg: false,
            temperature,
            pressure,
            t: 0.0,
            forced_end: None,
            normal_start: None,
            normal_done: 0,
            measurements: 0,
            powered: false,
        }
    }

    fn reset_data() -> [u8; 6] {
        let mut d = [0u8; 6];
        d[..3].copy_from_slice(&Self::raw_bytes(BMP_SKIPPED));
        d[3..].copy_from_slice(&Self::raw_bytes(BMP_SKIPPED));
        d
    }

    /// A 20-bit raw value as its msb, lsb and xlsb registers.
    fn raw_bytes(raw: u32) -> [u8; 3] {
        [
            (raw >> 12) as u8,
            (raw >> 4) as u8,
            ((raw & 0xF) << 4) as u8,
        ]
    }

    /// Everything but the settings back to the power-on state.
    fn power_on_reset(&mut self) {
        let (t, p, now) = (self.temperature, self.pressure, self.t);
        *self = Bmp280::new(t, p);
        self.t = now;
    }

    pub fn mode(&self) -> u8 {
        self.ctrl_meas & 3
    }

    /// The typical time a measurement takes at the oversampling ctrl_meas
    /// sets, in seconds: 1 ms, 2 ms a temperature sample and 2 ms a pressure
    /// sample plus 0.5 ms when pressure is measured (datasheet section 3.8.1
    /// and appendix B; 5.5 ms at ×1/×1, 37.5 ms at ×2/×16).
    pub fn measure_time(&self) -> f64 {
        let nt = bmp_oversampling(self.ctrl_meas >> 5) as f64;
        let np = bmp_oversampling(self.ctrl_meas >> 2) as f64;
        let ms = 1.0 + 2.0 * nt + if np > 0.0 { 2.0 * np + 0.5 } else { 0.0 };
        ms * 1e-3
    }

    fn standby(&self) -> f64 {
        BMP_STANDBY[(self.config >> 5) as usize & 7]
    }

    /// The raw temperature and pressure that the datasheet's compensation
    /// turns into the values set in the dialog, at the resolution ctrl_meas
    /// sets: the nearest the formulas can come, from the smaller raw value on
    /// a tie. The pressure is found with the `t_fine` of the temperature
    /// reported, as a sketch computes it; a skipped measurement reads 0x80000.
    pub fn raw(&self) -> (u32, u32) {
        let cal = self.calibration;
        let osrs_t = (self.ctrl_meas >> 5) & 7;
        let osrs_p = (self.ctrl_meas >> 2) & 7;
        let celsius = self.temperature.clamp(BMP_TEMPERATURE.0, BMP_TEMPERATURE.1);
        let pa = self.pressure.clamp(BMP_PRESSURE.0, BMP_PRESSURE.1) * 100.0;
        let t_target = (celsius * 100.0).round() as i64;
        let find_t = |step| nearest_raw(step, |a| cal.compensate_t(a).0 as i64, t_target, true);
        let adc_t = find_t(bmp_raw_step(osrs_t));
        let (_, t_fine) = cal.compensate_t(adc_t as i32);
        let adc_p = nearest_raw(
            bmp_raw_step(osrs_p),
            |a| cal.compensate_p(a, t_fine) as i64,
            pa.round() as i64,
            false,
        );
        let adc_t = if osrs_t == 0 { BMP_SKIPPED } else { adc_t };
        let adc_p = if osrs_p == 0 { BMP_SKIPPED } else { adc_p };
        (adc_t, adc_p)
    }

    /// A measurement finishes: the data registers take what it measured.
    fn take_measurement(&mut self) {
        let (adc_t, adc_p) = self.raw();
        self.data[..3].copy_from_slice(&Self::raw_bytes(adc_p));
        self.data[3..].copy_from_slice(&Self::raw_bytes(adc_t));
        self.measurements += 1;
    }

    /// Let the measurements due by the current time finish.
    pub fn update(&mut self) {
        if let Some(end) = self.forced_end {
            if self.t >= end {
                self.forced_end = None;
                self.take_measurement();
                // Back to sleep once a forced measurement is done.
                self.ctrl_meas &= !3;
            }
        }
        if let Some(start) = self.normal_start {
            let meas = self.measure_time();
            if self.t >= start + meas {
                let cycle = meas + self.standby();
                let done = ((self.t - start - meas) / cycle).floor() as u64 + 1;
                if done > self.normal_done {
                    self.normal_done = done;
                    self.take_measurement();
                }
            }
        }
    }

    /// A measurement is under way now: status bit 3.
    pub fn measuring(&self) -> bool {
        if let Some(end) = self.forced_end {
            return self.t < end;
        }
        match self.normal_start {
            Some(start) => {
                let meas = self.measure_time();
                let cycle = meas + self.standby();
                (self.t - start).rem_euclid(cycle) < meas
            }
            None => false,
        }
    }

    fn read_reg(&self, reg: u8) -> u8 {
        match reg {
            r if (BMP_CALIB..BMP_CALIB + 24).contains(&r) => {
                self.calibration.bytes()[(r - BMP_CALIB) as usize]
            }
            BMP_ID => BMP280_CHIP_ID,
            BMP_STATUS => (self.measuring() as u8) << 3,
            BMP_CTRL_MEAS => self.ctrl_meas,
            BMP_CONFIG => self.config,
            r if (BMP_DATA..BMP_DATA + 6).contains(&r) => self.data[(r - BMP_DATA) as usize],
            _ => 0,
        }
    }

    fn write_reg(&mut self, reg: u8, v: u8) {
        match reg {
            BMP_RESET if v == BMP_RESET_WORD => self.power_on_reset(),
            BMP_CTRL_MEAS => {
                self.ctrl_meas = v;
                self.forced_end = None;
                self.normal_start = None;
                self.normal_done = 0;
                match v & 3 {
                    1 | 2 => self.forced_end = Some(self.t + self.measure_time()),
                    3 => self.normal_start = Some(self.t),
                    _ => {}
                }
            }
            BMP_CONFIG => self.config = v,
            _ => {}
        }
    }
}

impl I2cTarget for Bmp280 {
    fn event(&mut self, ev: &I2cEvent) {
        match *ev {
            I2cEvent::Addressed { read, .. } => self.expect_reg = !read,
            I2cEvent::Written(b) => {
                // A write is pairs of register address and value.
                if self.expect_reg {
                    self.ptr = b;
                    self.expect_reg = false;
                } else {
                    if self.powered {
                        self.write_reg(self.ptr, b);
                    }
                    self.expect_reg = true;
                }
            }
            // A read goes on to the next register.
            I2cEvent::Read { .. } => self.ptr = self.ptr.wrapping_add(1),
            I2cEvent::Stopped => self.expect_reg = false,
        }
    }

    fn read(&mut self) -> u8 {
        let byte = self.read_reg(self.ptr);
        self.event(&I2cEvent::Read { byte, ack: true });
        byte
    }

    fn box_clone(&self) -> Box<dyn I2cTarget> {
        Box::new(self.clone())
    }
}

const BMP_POSTS: usize = 5;
const SDO: usize = 4;
const BMP_LABELS: [&str; BMP_POSTS] = ["GND", "VCC", "SDA", "SCL", "SDO"];
const BMP_W: i32 = 112;

/// A BMP280 module: GND, VCC, SDA, SCL and SDO down its left edge, at 0x76,
/// or 0x77 with SDO high. It reports the temperature and pressure set in its
/// edit dialog.
pub struct Bmp280Elm {
    base: Base,
    seat: Option<I2cSeat>,
    bmp: Bmp280,
    /// SDO as last seen.
    sdo: bool,
}

impl Bmp280Elm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, 25.0, 1013.25)
    }

    fn with(x: i32, y: i32, temperature: f64, pressure: f64) -> Self {
        let mut e = Bmp280Elm {
            base: Base::at(x, y),
            seat: None,
            bmp: Bmp280::new(temperature, pressure),
            sdo: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let temperature = toks.next_f64().unwrap_or(25.0);
        let pressure = toks.next_f64().unwrap_or(1013.25);
        let mut e = Bmp280Elm::with(x1, y1, temperature, pressure);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    fn address(&self) -> u8 {
        0x76 | self.sdo as u8
    }

    pub fn sensor(&self) -> &Bmp280 {
        &self.bmp
    }
}

impl Elm for Bmp280Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Bmp280
    }
    fn dump_type(&self) -> i32 {
        BMP280_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!(
            "{} {} {}",
            self.dump_base(),
            self.bmp.temperature,
            self.bmp.pressure
        )
    }
    fn post_count(&self) -> usize {
        BMP_POSTS
    }
    fn post(&self, n: usize) -> Point {
        post_at(&self.base, n.min(BMP_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = post_at(&self.base, 0);
        self.base.point2 = post_at(&self.base, BMP_POSTS - 1);
        self.base.x2 = x + 16 + BMP_W;
        self.base.y2 = y + (BMP_POSTS as i32 - 1) * PITCH;
        self.set_bbox(
            x,
            y - PITCH / 2,
            x + 16 + BMP_W,
            y + (BMP_POSTS as i32 + 1) * PITCH - PITCH / 2,
        );
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        stamp_bus(&self.base, BMP_POSTS, st);
    }

    fn step_finished(&mut self, st: &mut State) {
        let gnd = self.base.volts[GND];
        let powered = self.base.volts[VCC] - gnd > MIN_SUPPLY;
        if !powered && self.bmp.powered {
            self.bmp.power_on_reset();
        }
        self.bmp.powered = powered;
        self.bmp.t = st.t;
        // The address follows SDO as this step solved it (see MPU-6050).
        self.sdo = self.base.volts[SDO] - gnd > THRESHOLD;
        self.seat = st
            .i2c
            .attach(self.base.nodes[SDA], self.base.nodes[SCL], self.address());
        let Some(seat) = self.seat else {
            return;
        };
        for ev in st.i2c.take_inbox(seat) {
            self.bmp.event(&ev);
        }
        // A measurement the traffic started, or one that has come due, is
        // done before the next run reads it.
        self.bmp.update();
        st.i2c.set_target(seat, Box::new(self.bmp.clone()));
    }

    fn reset(&mut self) {
        self.bmp.t = 0.0;
        self.bmp.power_on_reset();
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        let b = &self.bmp;
        arr[0] = format!("BMP280 at {:#04x}", self.address());
        arr[1] = format!("T = {:.2} °C", b.temperature);
        arr[2] = format!("p = {:.2} hPa", b.pressure);
        arr[3] = match b.mode() {
            0 => "sleep",
            3 => "normal mode",
            _ => "forced measurement",
        }
        .to_string();
        arr[4] = format!("measurements = {}", b.measurements);
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        match n {
            0 => Some(EditInfo::text("Temperature (°C)", self.bmp.temperature)),
            1 => Some(EditInfo::text("Pressure (hPa)", self.bmp.pressure)),
            _ => None,
        }
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if !ei.value.is_finite() {
            return;
        }
        match n {
            0 => self.bmp.temperature = ei.value.clamp(BMP_TEMPERATURE.0, BMP_TEMPERATURE.1),
            1 => self.bmp.pressure = ei.value.clamp(BMP_PRESSURE.0, BMP_PRESSURE.1),
            _ => {}
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let b = &self.bmp;
        let lines = [
            format!("{:.2} °C", b.temperature),
            format!("{:.2} hPa", b.pressure),
        ];
        draw_module(
            &self.base,
            &BMP_LABELS,
            BMP_W,
            Color::rgb(110, 40, 140),
            "BMP280",
            &lines,
            d,
            ctx,
        );
    }
}

// ---------------------------------------------------------------------------
// BH1750
// ---------------------------------------------------------------------------

/// The BH1750 module, the last of the second batch of parts (248–252).
pub const BH1750_DUMP_TYPE: i32 = 252;

/// MTreg at power-on, and the range the datasheet allows it.
pub const BH_DEFAULT_MT: u8 = 69;
const BH_MT_RANGE: (u8, u8) = (31, 254);
/// The typical measurement times at MTreg 69: 120 ms in the
/// high-resolution modes, 16 ms in the low one.
const BH_TIME_H: f64 = 0.120;
const BH_TIME_L: f64 = 0.016;

/// A measurement mode, as its opcode selects it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BhMode {
    ContinuousH,
    ContinuousH2,
    ContinuousL,
    OnceH,
    OnceH2,
    OnceL,
}

impl BhMode {
    /// The mode an opcode starts, if it is a measurement opcode.
    pub fn from_opcode(op: u8) -> Option<BhMode> {
        Some(match op {
            0x10 => BhMode::ContinuousH,
            0x11 => BhMode::ContinuousH2,
            0x13 => BhMode::ContinuousL,
            0x20 => BhMode::OnceH,
            0x21 => BhMode::OnceH2,
            0x23 => BhMode::OnceL,
            _ => return None,
        })
    }

    fn one_time(self) -> bool {
        matches!(self, BhMode::OnceH | BhMode::OnceH2 | BhMode::OnceL)
    }

    fn low(self) -> bool {
        matches!(self, BhMode::ContinuousL | BhMode::OnceL)
    }

    /// High-resolution mode 2: half a lux a count.
    fn half(self) -> bool {
        matches!(self, BhMode::ContinuousH2 | BhMode::OnceH2)
    }

    fn name(self) -> &'static str {
        match self {
            BhMode::ContinuousH => "continuous H",
            BhMode::ContinuousH2 => "continuous H2",
            BhMode::ContinuousL => "continuous L",
            BhMode::OnceH => "one-time H",
            BhMode::OnceH2 => "one-time H2",
            BhMode::OnceL => "one-time L",
        }
    }
}

/// The BH1750 itself. It has no registers: each byte written is an opcode,
/// and a read returns the last measurement, high byte first.
#[derive(Clone, Debug)]
pub struct Bh1750 {
    /// The illuminance it sees, lx.
    pub lux: f64,
    /// MTreg as written.
    mt: u8,
    /// Powered on by opcode (as against the supply).
    on: bool,
    mode: Option<BhMode>,
    /// The measurement under way began at this time.
    since: f64,
    /// The data register.
    pub data: u16,
    /// Bytes read so far in the current read.
    byte: u8,
    /// Simulation time as of the last step.
    t: f64,
    pub measurements: u64,
    powered: bool,
}

impl Bh1750 {
    pub fn new(lux: f64) -> Self {
        Bh1750 {
            lux,
            mt: BH_DEFAULT_MT,
            on: false,
            mode: None,
            since: 0.0,
            data: 0,
            byte: 0,
            t: 0.0,
            measurements: 0,
            powered: false,
        }
    }

    /// MTreg as the measurement uses it, inside the datasheet's range.
    pub fn mtreg(&self) -> u8 {
        self.mt.clamp(BH_MT_RANGE.0, BH_MT_RANGE.1)
    }

    /// The typical time a measurement in `mode` takes, in proportion to
    /// MTreg.
    pub fn measure_time(&self, mode: BhMode) -> f64 {
        let base = if mode.low() { BH_TIME_L } else { BH_TIME_H };
        base * self.mtreg() as f64 / BH_DEFAULT_MT as f64
    }

    /// The count a measurement in `mode` gives: lux × 1.2 × MTreg / 69
    /// (datasheet: "(1 / 1.2) × (69 / X)" lx a count at MTreg X), twice
    /// that in mode 2; the low-resolution mode sees the illuminance in 4 lx
    /// steps. Rounded down, at most 65535.
    pub fn count(&self, mode: BhMode) -> u16 {
        let mut lux = self.lux.max(0.0);
        if mode.low() {
            lux = (lux / 4.0).floor() * 4.0;
        }
        let per_lux = 1.2 * self.mtreg() as f64 / BH_DEFAULT_MT as f64;
        let c = lux * per_lux * if mode.half() { 2.0 } else { 1.0 };
        c.floor().clamp(0.0, 65535.0) as u16
    }

    /// Let the measurements due by the current time finish.
    pub fn update(&mut self) {
        let Some(mode) = self.mode else {
            return;
        };
        let dt = self.measure_time(mode);
        if self.t < self.since + dt {
            return;
        }
        self.data = self.count(mode);
        self.measurements += 1;
        if mode.one_time() {
            // One measurement, then power down.
            self.mode = None;
            self.on = false;
        } else {
            let n = ((self.t - self.since) / dt).floor();
            self.since += n * dt;
        }
    }

    /// A measurement under way starts again from now.
    fn restart(&mut self) {
        if self.mode.is_some() {
            self.since = self.t;
        }
    }

    /// Carry out one opcode.
    pub fn opcode(&mut self, op: u8) {
        match op {
            0x00 => {
                self.on = false;
                self.mode = None;
            }
            0x01 => self.on = true,
            // Reset clears the data register, and only when powered on.
            0x07 => {
                if self.on {
                    self.data = 0;
                }
            }
            0x40..=0x47 => {
                self.mt = (self.mt & 0x1F) | ((op & 7) << 5);
                self.restart();
            }
            0x60..=0x7F => {
                self.mt = (self.mt & 0xE0) | (op & 0x1F);
                self.restart();
            }
            _ => {
                if let Some(mode) = BhMode::from_opcode(op) {
                    self.on = true;
                    self.mode = Some(mode);
                    self.since = self.t;
                }
            }
        }
    }
}

impl I2cTarget for Bh1750 {
    fn event(&mut self, ev: &I2cEvent) {
        match *ev {
            I2cEvent::Addressed { .. } => self.byte = 0,
            I2cEvent::Written(op) => {
                if self.powered {
                    self.opcode(op);
                }
            }
            I2cEvent::Read { .. } => self.byte = self.byte.saturating_add(1),
            I2cEvent::Stopped => {}
        }
    }

    fn read(&mut self) -> u8 {
        let byte = match self.byte {
            0 => (self.data >> 8) as u8,
            1 => self.data as u8,
            _ => crate::i2c::RELEASED,
        };
        self.event(&I2cEvent::Read { byte, ack: true });
        byte
    }

    fn box_clone(&self) -> Box<dyn I2cTarget> {
        Box::new(self.clone())
    }
}

const BH_POSTS: usize = 5;
const ADDR: usize = 4;
const BH_LABELS: [&str; BH_POSTS] = ["GND", "VCC", "SDA", "SCL", "ADDR"];
const BH_W: i32 = 112;

/// A BH1750 module (GY-302): GND, VCC, SDA, SCL and ADDR down its left
/// edge, at 0x23, or 0x5C with ADDR high. It sees the illuminance set in its
/// edit dialog.
pub struct Bh1750Elm {
    base: Base,
    seat: Option<I2cSeat>,
    bh: Bh1750,
    /// ADDR as last seen.
    addr_high: bool,
}

impl Bh1750Elm {
    pub fn new(x: i32, y: i32) -> Self {
        Self::with(x, y, 250.0)
    }

    fn with(x: i32, y: i32, lux: f64) -> Self {
        let mut e = Bh1750Elm {
            base: Base::at(x, y),
            seat: None,
            bh: Bh1750::new(lux),
            addr_high: false,
        };
        e.base.no_diagonal = true;
        e.set_points();
        e
    }

    pub fn undump(x1: i32, y1: i32, x2: i32, y2: i32, f: i32, toks: &mut Tokens) -> Option<Self> {
        let lux = toks.next_f64().unwrap_or(250.0);
        let mut e = Bh1750Elm::with(x1, y1, lux);
        e.base = Base::at_points(x1, y1, x2, y2, f);
        e.base.no_diagonal = true;
        e.set_points();
        Some(e)
    }

    fn address(&self) -> u8 {
        if self.addr_high {
            0x5C
        } else {
            0x23
        }
    }

    pub fn sensor(&self) -> &Bh1750 {
        &self.bh
    }
}

impl Elm for Bh1750Elm {
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }
    fn kind(&self) -> ElmKind {
        ElmKind::Bh1750
    }
    fn dump_type(&self) -> i32 {
        BH1750_DUMP_TYPE
    }
    fn dump(&self) -> String {
        format!("{} {}", self.dump_base(), self.bh.lux)
    }
    fn post_count(&self) -> usize {
        BH_POSTS
    }
    fn post(&self, n: usize) -> Point {
        post_at(&self.base, n.min(BH_POSTS - 1))
    }
    fn resizable(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        let (x, y) = (self.base.x, self.base.y);
        self.base.point1 = post_at(&self.base, 0);
        self.base.point2 = post_at(&self.base, BH_POSTS - 1);
        self.base.x2 = x + 16 + BH_W;
        self.base.y2 = y + (BH_POSTS as i32 - 1) * PITCH;
        self.set_bbox(
            x,
            y - PITCH / 2,
            x + 16 + BH_W,
            y + (BH_POSTS as i32 + 1) * PITCH - PITCH / 2,
        );
    }

    fn get_current_into_node(&self, _n: usize) -> f64 {
        0.0
    }

    fn stamp(&mut self, st: &mut State) {
        stamp_bus(&self.base, BH_POSTS, st);
    }

    fn step_finished(&mut self, st: &mut State) {
        let gnd = self.base.volts[GND];
        let powered = self.base.volts[VCC] - gnd > MIN_SUPPLY;
        if !powered && self.bh.powered {
            let lux = self.bh.lux;
            self.bh = Bh1750::new(lux);
        }
        self.bh.powered = powered;
        self.bh.t = st.t;
        // The address follows ADDR as this step solved it (see MPU-6050).
        self.addr_high = self.base.volts[ADDR] - gnd > THRESHOLD;
        self.seat = st
            .i2c
            .attach(self.base.nodes[SDA], self.base.nodes[SCL], self.address());
        let Some(seat) = self.seat else {
            return;
        };
        for ev in st.i2c.take_inbox(seat) {
            self.bh.event(&ev);
        }
        self.bh.update();
        st.i2c.set_target(seat, Box::new(self.bh.clone()));
    }

    fn reset(&mut self) {
        let lux = self.bh.lux;
        self.bh = Bh1750::new(lux);
        self.base.volts.fill(0.0);
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        let b = &self.bh;
        arr[0] = format!("BH1750 at {:#04x}", self.address());
        arr[1] = format!("E = {} lx", b.lux);
        arr[2] = match b.mode {
            Some(m) => m.name().to_string(),
            None if b.on => "powered on".to_string(),
            None => "powered down".to_string(),
        };
        arr[3] = format!("MTreg = {}", b.mtreg());
        arr[4] = format!("count = {}", b.data);
    }

    fn edit_info(&self, n: usize) -> Option<EditInfo> {
        (n == 0).then(|| EditInfo::text("Illuminance (lx)", self.bh.lux))
    }

    fn set_edit_value(&mut self, n: usize, ei: &EditInfo, _st: &mut State) {
        if n == 0 && ei.value.is_finite() {
            self.bh.lux = ei.value.clamp(0.0, 100_000.0);
        }
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let lines = [format!("{} lx", self.bh.lux)];
        draw_module(
            &self.base,
            &BH_LABELS,
            BH_W,
            Color::rgb(30, 110, 110),
            "BH1750",
            &lines,
            d,
            ctx,
        );
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch (this family's entry points)
// ---------------------------------------------------------------------------

pub const OWNED_TYPES: &[i32] = &[
    DS3231_DUMP_TYPE,
    MPU6050_DUMP_TYPE,
    BMP280_DUMP_TYPE,
    BH1750_DUMP_TYPE,
    DS1307_DUMP_TYPE,
];
pub const OWNED_CLASSES: &[&str] = &[
    "Ds3231Elm",
    "Mpu6050Elm",
    "Bmp280Elm",
    "Bh1750Elm",
    "Ds1307Elm",
];

pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    match tint {
        DS3231_DUMP_TYPE => Some(ElmKind::Ds3231),
        DS1307_DUMP_TYPE => Some(ElmKind::Ds1307),
        MPU6050_DUMP_TYPE => Some(ElmKind::Mpu6050),
        BMP280_DUMP_TYPE => Some(ElmKind::Bmp280),
        BH1750_DUMP_TYPE => Some(ElmKind::Bh1750),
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
        "Ds1307Elm" => Some(Box::new(Ds1307Elm::new(x1, y1))),
        "Mpu6050Elm" => Some(Box::new(Mpu6050Elm::new(x1, y1))),
        "Bmp280Elm" => Some(Box::new(Bmp280Elm::new(x1, y1))),
        "Bh1750Elm" => Some(Box::new(Bh1750Elm::new(x1, y1))),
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
        DS1307_DUMP_TYPE => Some(Box::new(Ds1307Elm::undump(x1, y1, x2, y2, f, toks)?)),
        MPU6050_DUMP_TYPE => Some(Box::new(Mpu6050Elm::undump(x1, y1, x2, y2, f, toks)?)),
        BMP280_DUMP_TYPE => Some(Box::new(Bmp280Elm::undump(x1, y1, x2, y2, f, toks)?)),
        BH1750_DUMP_TYPE => Some(Box::new(Bh1750Elm::undump(x1, y1, x2, y2, f, toks)?)),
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

    fn ds1307_at(t: f64, running: bool) -> Ds1307 {
        let mut c = Ds1307::new(DEFAULT_START.to_seconds() as f64, running);
        c.powered = true;
        c.t = t;
        c
    }

    #[test]
    fn the_ds1307_runs_and_halts_with_its_ch_bit() {
        let mut c = ds1307_at(3725.5, true);
        let regs: Vec<u8> = (0..8).map(|r| c.view(r)).collect();
        // 2026-01-01 was a Thursday: day 5; control 0x03 out of reset.
        assert_eq!(regs, [0x05, 0x02, 0x13, 5, 0x01, 0x01, 0x26, 0x03]);
        // Setting CH with the seconds stops the clock there.
        c.write(0, CH | 0x30);
        c.t = 4000.0;
        assert_eq!(c.view(0), CH | 0x30, "halted at 30 s");
        assert_eq!(c.view(1), 0x02);
        // Clearing it starts the clock again from where it stood.
        c.write(0, 0x30);
        c.t = 4010.0;
        assert_eq!(c.view(0), 0x40);
        assert!(c.running());
        // A new chip comes up halted.
        let fresh = ds1307_at(100.0, false);
        assert_eq!(fresh.view(0), CH, "stopped at 12:00:00");
    }

    #[test]
    fn the_ds1307_day_counter_keeps_the_value_written() {
        let mut c = ds1307_at(0.0, true);
        // A sketch that counts Monday as 1 writes 4 on a Thursday.
        c.write(3, 4);
        assert_eq!(c.view(3), 4);
        // At midnight it counts on from there, past 7 back to 1.
        c.t = 12.0 * 3600.0;
        assert_eq!(c.view(3), 5);
        c.t += 3.0 * 86_400.0;
        assert_eq!(c.view(3), 1);
        // Setting the date leaves the counter alone.
        c.write(4, 0x15);
        assert_eq!(c.view(3), 1);
    }

    #[test]
    fn the_ds1307_ram_holds_bytes_and_the_pointer_wraps_at_0x3f() {
        let mut c = ds1307_at(0.0, true);
        c.write(0x08, 0xAB);
        c.write(0x3F, 0xCD);
        assert_eq!((c.view(0x08), c.view(0x3F)), (0xAB, 0xCD));
        // The address byte, pointer 0x3F, then a read of 0x3F and one of
        // 0x00: the pointer wraps.
        c.event(&I2cEvent::Addressed {
            addr: RTC_ADDR,
            read: false,
            ack: true,
        });
        c.event(&I2cEvent::Written(0x3F));
        c.event(&I2cEvent::Addressed {
            addr: RTC_ADDR,
            read: true,
            ack: true,
        });
        assert_eq!(c.read(), 0xCD);
        assert_eq!(c.read(), 0x00, "the seconds, running from 12:00:00");
        // The control register keeps only OUT, SQWE and RS1/RS0.
        c.write(0x07, 0xFF);
        assert_eq!(c.view(0x07), 0x93);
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
    fn the_bmp280_compensation_matches_the_datasheet_example() {
        // Section 3.12: with its example trimming values, adc_T = 519888
        // is 25.08 °C (t_fine 128422). Its adc_P = 415148 is 100653.27 Pa
        // by the double-precision formula; the 32-bit integer one, worked
        // through by hand in 32-bit arithmetic, gives 100656 Pa.
        let cal = BMP280_EXAMPLE_CALIBRATION;
        assert_eq!(cal.compensate_t(519_888), (2508, 128_422));
        assert_eq!(cal.compensate_p(415_148, 128_422), 100_656);
    }

    #[test]
    fn the_bmp280_trimming_registers_are_little_endian() {
        let b = BMP280_EXAMPLE_CALIBRATION.bytes();
        // dig_T1 27504 = 0x6B70; dig_T3 −1000 = 0xFC18; dig_P9 6000 = 0x1770.
        assert_eq!(&b[0..2], &[0x70, 0x6B]);
        assert_eq!(&b[4..6], &[0x18, 0xFC]);
        assert_eq!(&b[22..24], &[0x70, 0x17]);
    }

    /// A powered BMP280 at `celsius` and `hpa` with ctrl_meas `ctrl`.
    fn bmp(celsius: f64, hpa: f64, ctrl: u8) -> Bmp280 {
        let mut b = Bmp280::new(celsius, hpa);
        b.powered = true;
        b.ctrl_meas = ctrl;
        b
    }

    /// What a sketch computes from the data registers.
    fn compensated(b: &Bmp280) -> (i32, u32) {
        let d = b.data;
        let adc_p = ((d[0] as i32) << 12) | ((d[1] as i32) << 4) | (d[2] as i32 >> 4);
        let adc_t = ((d[3] as i32) << 12) | ((d[4] as i32) << 4) | (d[5] as i32 >> 4);
        let (t, t_fine) = b.calibration.compensate_t(adc_t);
        (t, b.calibration.compensate_p(adc_p, t_fine))
    }

    #[test]
    fn the_raw_values_come_back_through_the_compensation_as_set() {
        // Temperature ×2 and pressure ×16 (0x54): 17- and 20-bit raw values,
        // fine enough to hit 0.01 °C and 1 Pa exactly.
        for (celsius, hpa, want) in [
            (22.5, 1013.25, (2250, 101_325)),
            (-10.0, 900.0, (-1000, 90_000)),
            (25.0, 1000.0, (2500, 100_000)),
        ] {
            let mut b = bmp(celsius, hpa, 0x54);
            b.take_measurement();
            assert_eq!(compensated(&b), want, "{celsius} °C {hpa} hPa");
            let (adc_t, _) = b.raw();
            assert_eq!(adc_t % 8, 0, "17 bits");
        }
        // At ×1 both are 16-bit: the temperature still lands on 0.01 °C
        // (a raw step is about 0.005 °C) but the pressure only to within
        // the 2.62 Pa the datasheet gives for that resolution.
        let mut b = bmp(22.5, 1013.25, 0x24);
        b.take_measurement();
        let (t, p) = compensated(&b);
        assert_eq!(t, 2250);
        assert!((p as i64 - 101_325).abs() <= 2, "{p} Pa");
        assert_eq!(b.raw().1 % 16, 0, "16 bits");
    }

    #[test]
    fn a_skipped_measurement_reads_0x80000() {
        // Temperature skipped (osrs_t 0), pressure ×1.
        let mut b = bmp(22.5, 1013.25, 0x04);
        b.take_measurement();
        assert_eq!(&b.data[3..], &[0x80, 0x00, 0x00]);
        assert_ne!(&b.data[..3], &[0x80, 0x00, 0x00]);
        assert_eq!(Bmp280::new(0.0, 1000.0).data, [0x80, 0, 0, 0x80, 0, 0]);
    }

    #[test]
    fn a_forced_measurement_takes_its_conversion_time_then_sleeps() {
        // ×2 temperature and ×16 pressure: 1 + 2·2 + 2·16 + 0.5 = 37.5 ms.
        let mut b = bmp(22.5, 1013.25, 0);
        b.t = 1.0;
        b.write_reg(BMP_CTRL_MEAS, 0x55);
        assert_eq!(b.mode(), 1);
        assert!((b.measure_time() - 0.0375).abs() < 1e-12);
        assert_eq!(b.read_reg(BMP_STATUS), 0x08, "measuring");
        b.t = 1.0374;
        b.update();
        assert_eq!(b.read_reg(BMP_STATUS), 0x08);
        assert_eq!(b.measurements, 0);
        b.t = 1.0376;
        b.update();
        assert_eq!(b.read_reg(BMP_STATUS), 0x00);
        assert_eq!(b.mode(), 0, "back to sleep");
        assert_eq!(b.measurements, 1);
        assert_eq!(compensated(&b), (2250, 101_325));
        // ×1/×1 is the datasheet's 5.5 ms "ultra low power" setting.
        b.write_reg(BMP_CTRL_MEAS, 0x25);
        assert!((b.measure_time() - 0.0055).abs() < 1e-12);
    }

    #[test]
    fn normal_mode_measures_every_conversion_plus_standby() {
        // ×1/×1 (5.5 ms) with t_sb = 62.5 ms: a cycle of 68 ms.
        let mut b = bmp(20.0, 1000.0, 0);
        b.config = 1 << 5;
        b.write_reg(BMP_CTRL_MEAS, 0x27);
        assert!(b.measuring());
        b.t = 0.005;
        b.update();
        assert_eq!(b.measurements, 0);
        b.t = 0.006;
        b.update();
        assert_eq!(b.measurements, 1);
        assert!(!b.measuring(), "in standby");
        assert_eq!(b.mode(), 3, "normal mode stays");
        b.t = 0.069;
        b.update();
        assert!(b.measuring(), "the second conversion under way");
        assert_eq!(b.measurements, 1);
        b.t = 0.074;
        b.update();
        assert_eq!(b.measurements, 2);
    }

    #[test]
    fn the_bmp280_takes_register_value_pairs_and_resets_on_0xb6() {
        let mut b = bmp(20.0, 1000.0, 0);
        let addressed = |read| I2cEvent::Addressed {
            addr: 0x76,
            read,
            ack: true,
        };
        for ev in [
            addressed(false),
            I2cEvent::Written(BMP_CONFIG),
            I2cEvent::Written(0xA0),
            I2cEvent::Written(BMP_CTRL_MEAS),
            I2cEvent::Written(0x24),
            I2cEvent::Stopped,
            addressed(false),
            I2cEvent::Written(BMP_ID),
            addressed(true),
        ] {
            b.event(&ev);
        }
        assert_eq!((b.config, b.ctrl_meas), (0xA0, 0x24));
        assert_eq!(b.read(), BMP280_CHIP_ID);
        // The pointer moves on: 0xD1 reads 0.
        assert_eq!(b.read(), 0);
        // Anything but 0xB6 to the reset register does nothing.
        b.write_reg(BMP_RESET, 0x00);
        assert_eq!(b.ctrl_meas, 0x24);
        b.write_reg(BMP_RESET, BMP_RESET_WORD);
        assert_eq!((b.config, b.ctrl_meas), (0, 0));
        assert_eq!(b.read_reg(BMP_ID), BMP280_CHIP_ID);
    }

    /// A BH1750 on its supply at `lux`.
    fn bh(lux: f64) -> Bh1750 {
        let mut b = Bh1750::new(lux);
        b.powered = true;
        b
    }

    #[test]
    fn a_bh1750_count_is_lux_times_1_2_scaled_by_mtreg() {
        // 250 lx: 300 counts at MTreg 69 (datasheet: 1/1.2 lx a count),
        // twice that in mode 2 or at MTreg 138; the low-resolution mode sees
        // 248 lx (4 lx steps): 248 × 1.2 = 297.6 → 297.
        let mut b = bh(250.0);
        assert_eq!(b.count(BhMode::ContinuousH), 300);
        assert_eq!(b.count(BhMode::OnceH2), 600);
        assert_eq!(b.count(BhMode::ContinuousL), 297);
        // MTreg 138 = 0b1000_1010: 0x40 | 0b100, 0x60 | 0b01010.
        b.opcode(0x44);
        b.opcode(0x6A);
        assert_eq!(b.mtreg(), 138);
        assert_eq!(b.count(BhMode::ContinuousH), 600);
        assert!((b.measure_time(BhMode::ContinuousH) - 0.240).abs() < 1e-12);
        // Outside 31..254 the measurement keeps to the range.
        b.opcode(0x40);
        b.opcode(0x60);
        assert_eq!(b.mtreg(), 31);
        // Saturates at 16 bits.
        let big = bh(100_000.0);
        assert_eq!(big.count(BhMode::ContinuousH2), 65535);
    }

    #[test]
    fn continuous_h_mode_measures_every_120_ms() {
        let mut b = bh(250.0);
        b.opcode(0x01);
        b.opcode(0x10);
        b.t = 0.119;
        b.update();
        assert_eq!((b.data, b.measurements), (0, 0), "not done yet");
        b.t = 0.121;
        b.update();
        assert_eq!((b.data, b.measurements), (300, 1));
        b.lux = 100.0;
        b.t = 0.239;
        b.update();
        assert_eq!(b.data, 300, "the next one is still under way");
        b.t = 0.241;
        b.update();
        assert_eq!(b.data, 120);
        assert_eq!(b.mode, Some(BhMode::ContinuousH));
    }

    #[test]
    fn a_one_time_measurement_powers_down_and_reset_needs_power() {
        // One-time L: 16 ms, then powered down; a reset is not taken while
        // powered down, and is once powered on.
        let mut b = bh(250.0);
        b.opcode(0x23);
        b.t = 0.017;
        b.update();
        assert_eq!(b.data, 297);
        assert!(!b.on && b.mode.is_none());
        b.opcode(0x07);
        assert_eq!(b.data, 297);
        b.opcode(0x01);
        b.opcode(0x07);
        assert_eq!(b.data, 0);
    }

    #[test]
    fn a_bh1750_read_is_the_count_high_byte_first() {
        let mut b = bh(250.0);
        b.data = 0x012C;
        b.event(&I2cEvent::Addressed {
            addr: 0x23,
            read: true,
            ack: true,
        });
        assert_eq!((b.read(), b.read(), b.read()), (0x01, 0x2C, 0xFF));
        // Opcodes only land with the supply up.
        let mut off = Bh1750::new(250.0);
        off.event(&I2cEvent::Written(0x10));
        assert_eq!(off.mode, None);
    }

    #[test]
    fn they_are_their_own_kinds_reached_by_menu_and_file() {
        for (class, tint, kind) in [
            ("Ds3231Elm", DS3231_DUMP_TYPE, ElmKind::Ds3231),
            ("Mpu6050Elm", MPU6050_DUMP_TYPE, ElmKind::Mpu6050),
            ("Bmp280Elm", BMP280_DUMP_TYPE, ElmKind::Bmp280),
            ("Bh1750Elm", BH1750_DUMP_TYPE, ElmKind::Bh1750),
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

// SPDX-License-Identifier: GPL-2.0-or-later
//! PIO programs on the Raspberry Pi Pico, from the libraries that use them:
//! arduino-pico's `Servo` (`servo.pio`) and `tone` (`tone2.pio`), and
//! Adafruit NeoPixel 1.15.5 (`ws2812` on the RP2040).
//!
//! The fixtures are the `.ino.txt` sketches beside them, compiled by
//! arduino-cli 1.5.1 for `rp2040:rp2040:rpipico:usbstack=nousb` (arduino-pico
//! 6.1.0). Every expected width and period below is worked out from the
//! program and the library's arithmetic, not read off the model.

mod harness;

use circuit_core::elm::neopixel::Ws2812Chain;
use circuit_core::elm::pico::PicoElm;
use circuit_core::elm::{Elm, ElmKind};
use circuit_core::rp2040::{PadChange, PadDrive, Rp2040};
use harness::*;

const SERVO: &[u8] = include_bytes!("fixtures/rp2040/servo.bin");
const TONE: &[u8] = include_bytes!("fixtures/rp2040/tone.bin");
const NEOPIXEL: &[u8] = include_bytes!("fixtures/rp2040/neopixel.bin");

fn chip(file: &[u8]) -> Rp2040 {
    let mut chip = Rp2040::new();
    chip.load_flash(file).expect("the firmware boots");
    chip
}

/// Run to `ms` of firmware time, collecting the console and the changes of
/// `pin` (times in nanoseconds, levels only).
fn run(chip: &mut Rp2040, ms: u64, pin: usize) -> (String, Vec<(u64, bool)>) {
    let mut out = Vec::new();
    let mut edges: Vec<(u64, bool)> = Vec::new();
    while chip.bus.micros() < ms * 1000 {
        chip.run(1_000_000);
        out.extend(chip.take_console());
        for PadChange { tick, pad, drive } in chip.take_pad_changes() {
            let level = drive == PadDrive::High;
            if pad == pin && edges.last().map_or(true, |e| e.1 != level) {
                edges.push((tick, level));
            }
        }
        assert_eq!(chip.halt(), None);
    }
    (String::from_utf8(out).unwrap(), edges)
}

/// High times, in nanoseconds, of the pulses that start after `from_ns`.
fn highs(edges: &[(u64, bool)], from_ns: u64) -> Vec<u64> {
    edges
        .windows(2)
        .filter(|w| w[0].1 && !w[1].1 && w[0].0 >= from_ns)
        .map(|w| w[1].0 - w[0].0)
        .collect()
}

#[test]
fn servo_pulses_are_the_widths_write_asked_for() {
    let mut c = chip(SERVO);
    let (text, edges) = run(&mut c, 1_600, 15);
    assert_eq!(text, "write 0\nwrite 90\nwrite 180\n");
    // attach(15, 544, 2400): write(a) is 544 + a × 1856 / 180 µs (the
    // library's improved_map), so 544, 1472 and 2400 µs. The PIO counts
    // thirds of that in cycles (usToPIOCycles(us) / 3 at 200 MHz) and holds
    // the pin high from where its countdown meets the width to the end of
    // the period: three cycles a count, give or take the few cycles of the
    // loop's entry.
    let pulses = highs(&edges, 0);
    assert!(pulses.len() > 70, "{} pulses", pulses.len());
    let at = |ms: u64| -> u64 {
        let h = highs(&edges, ms * 1_000_000);
        h[1]
    };
    for (ms, us) in [(200, 544), (700, 1472), (1_200, 2400)] {
        let w = at(ms);
        let expected = us * 1000;
        assert!(
            w.abs_diff(expected) <= 60,
            "at {ms} ms: {w} ns, not {expected}"
        );
    }
    // One pulse a 20 ms period (usToPIOCycles(20000) / 3 counts).
    let rises: Vec<u64> = edges.iter().filter(|e| e.1).map(|e| e.0).collect();
    let period = rises[20] - rises[19];
    assert!(period.abs_diff(20_000_000) <= 100, "period {period} ns");
}

#[test]
fn tone_is_a_square_wave_at_the_asked_frequency() {
    let mut c = chip(TONE);
    let (text, edges) = run(&mut c, 400, 14);
    assert_eq!(text, "1000 Hz\r\n440 Hz\r\noff\r\n");
    // tone(pin, f): the PIO waits (200 MHz + f) / 2f − 3 counts a half
    // period, and each half period is that many plus three instructions:
    // 100 000 cycles (500 µs) at 1 kHz; at 440 Hz (200 000 440 / 880 = 227
    // 273) exactly 227 273 cycles, 1 136 365 ns.
    let halves: Vec<(u64, u64)> = edges
        .windows(2)
        .map(|w| (w[0].0, w[1].0 - w[0].0))
        .collect();
    let in_window = |from: u64, to: u64| -> Vec<u64> {
        halves
            .iter()
            .filter(|h| h.0 > from * 1_000_000 && h.0 + h.1 < to * 1_000_000)
            .map(|h| h.1)
            .collect()
    };
    let first = in_window(20, 90);
    assert!(first.len() > 100, "{} half periods", first.len());
    assert!(first.iter().all(|&h| h == 500_000), "{first:?}");
    let second = in_window(120, 280);
    assert!(second.len() > 100);
    assert!(second.iter().all(|&h| h == 1_136_365), "{second:?}");
    // noTone 300 ms after the first tone (which follows the start-up, a
    // few milliseconds): nothing after.
    let start = edges.iter().find(|e| e.1).unwrap().0;
    assert!(
        edges.last().unwrap().0 < start + 300_500_000,
        "{:?}",
        edges.last()
    );
}

#[test]
fn neopixel_sends_the_colours_a_ws2812_latches() {
    let mut c = chip(NEOPIXEL);
    let (text, edges) = run(&mut c, 120, 16);
    assert_eq!(text, "shown 10 20 30\r\nshown 0 255 0\r\n");
    // Decode with the WS2812 decoder the strip element uses, on a clock of
    // nanoseconds.
    const NS: u64 = 1_000_000_000;
    let mut led = Ws2812Chain::new(1);
    let mut latched = Vec::new();
    for &(ns, high) in &edges {
        led.edge(ns, high, NS);
        if led.pixel(0) != latched.last().copied() {
            if let Some(rgb) = led.pixel(0) {
                latched.push(rgb);
            }
        }
    }
    led.settle(edges.last().unwrap().0 + 1_000_000, NS);
    if led.pixel(0) != latched.last().copied() {
        latched.push(led.pixel(0).unwrap());
    }
    assert_eq!(latched, [(10, 20, 30), (0, 255, 0)]);
    // 800 kHz: each bit is 1.25 µs (the ws2812 program's 10 cycles at a
    // divider of 200 MHz / 8 MHz = 25).
    let rises: Vec<u64> = edges.iter().filter(|e| e.1).map(|e| e.0).collect();
    assert_eq!(rises[2] - rises[1], 1_250);
}

#[test]
fn the_servo_element_follows_a_pico_driving_it() {
    // Pin 20 (GP15) at (0, 320); the servo's PWM, V+ and GND posts at
    // (-160, 320), (-160, 336), (-160, 352). One millisecond of firmware a
    // step: 500 steps a write.
    let mut e = PicoElm::new(0, 0);
    e.ns_per_step = 1_000_000;
    e.load_firmware_bin(SERVO).unwrap();
    let body = join(&[
        e.dump(),
        "223 -160 320 -48 352 0".to_string(),
        wire((0, 320), (-160, 320)),
        "R -160 336 -208 336 0 0 40 5 0 0 0.5".to_string(),
        gnd((-160, 352)),
    ]);
    let mut c = Circuit::new(&body);
    let s = c.elm(ElmKind::Servo);
    let angle = |c: &Circuit| {
        let mut info = vec![String::new(); 8];
        c.sim.elms[s].get_info(&mut info);
        info[1].clone()
    };
    let mut done = 0;
    for (until, expected) in [
        (300, "angle = 0.0°"),
        (800, "angle = 90.0°"),
        (1_300, "angle = 180.0°"),
    ] {
        c.run(until - done);
        done = until;
        c.assert_clean();
        assert_eq!(angle(&c), expected, "at step {until}");
    }
}

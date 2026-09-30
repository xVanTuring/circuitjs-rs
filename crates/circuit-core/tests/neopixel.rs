// SPDX-License-Identifier: GPL-2.0-or-later
//! A WS2812 strip driven by the Adafruit NeoPixel library, on both boards.
//!
//! `neopixel_uno.hex` is `neopixel_uno.ino.txt` compiled by arduino-cli
//! (`arduino:avr:uno` 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7, Adafruit
//! NeoPixel 1.15.5): the library bit-bangs the line with cycle-counted
//! assembly, 20 cycles a bit. `esp32c3/neopixel.bin` is the same sketch for
//! `esp32:esp32:esp32c3` (core 3.3.11), where the library hands the bits to
//! the RMT peripheral. Frame k sets LED i to (i·32, k, 255 − i·32) and the
//! sketch prints k after `show()`.

mod harness;

use circuit_core::avr;
use circuit_core::elm::esp32c3::Esp32c3Elm;
use circuit_core::elm::{Elm, ElmKind};
use harness::*;

const UNO_HEX: &str = include_str!("fixtures/neopixel_uno.hex");
const ESP32_BIN: &[u8] = include_bytes!("fixtures/esp32c3/neopixel.bin");

fn uno(cycles_per_step: u32) -> String {
    let img = avr::parse_hex(UNO_HEX).expect("the fixture parses");
    format!(
        "217 0 0 176 240 0 {cycles_per_step} {} {}",
        img.start,
        avr::b64_encode(&img.bytes)
    )
}

fn esp32(ticks: i64) -> String {
    let mut e = Esp32c3Elm::new(0, 0);
    e.ticks_per_step = ticks;
    e.load_firmware_bin(ESP32_BIN)
        .expect("the application boots");
    e.dump()
}

fn net(p: (i32, i32), name: &str, dx: i32) -> String {
    format!("207 {} {} {} {} 0 {name}", p.0, p.1, p.0 + dx, p.1)
}

/// A strip of eight at (-400, 32) — DIN, 5V, GND down its left edge — with a
/// 5 V rail, DIN on net DATA.
fn strip_parts(supply: f64) -> Vec<String> {
    vec![
        "232 -400 32 -188 64 0 8".to_string(),
        net((-400, 32), "DATA", -16),
        format!("R -400 48 -440 48 0 0 40 {supply} 0 0 0.5"),
        gnd((-400, 64)),
    ]
}

/// Run until the board has printed a line holding `frame`, and return the
/// strip's info lines.
fn run_to_frame(c: &mut Circuit, board: ElmKind, frame: u32, limit: u32) -> Vec<String> {
    let b = c.elm(board);
    let mut text = String::new();
    for _ in 0..limit {
        c.run(1);
        let out = c.sim.elms[b]
            .take_serial()
            .expect("the board has a console");
        text.push_str(&String::from_utf8(out).unwrap());
        if text.lines().any(|l| l == frame.to_string()) {
            break;
        }
    }
    assert!(
        text.lines().any(|l| l == frame.to_string()),
        "frame {frame} never came: {text:?}"
    );
    // The frame latches 50 µs after its last bit, which is before the
    // print ends; one more step is plenty either way.
    c.run(1);
    let mut arr = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Ws2812Strip)].get_info(&mut arr);
    arr
}

/// What frame k shows, as the info line lists it.
fn expected(k: u32) -> String {
    let colours: Vec<String> = (0..8)
        .map(|i| format!("{:02x}{:02x}{:02x}", i * 32, k, 255 - i * 32))
        .collect();
    format!("LED 0-7: {}", colours.join(" "))
}

#[test]
fn the_uno_drives_a_strip_through_the_neopixel_library() {
    // 20 ms of loop is 320 000 cycles: at 16 000 cycles a step (1 ms) a
    // frame is 20 steps; the 192 bits of one show() take 3840 cycles.
    for strip_first in [false, true] {
        let mut parts = vec![uno(16_000)];
        if strip_first {
            parts.splice(0..0, strip_parts(5.0));
        } else {
            parts.extend(strip_parts(5.0));
        }
        parts.push(net((0, 112), "DATA", -16));
        let mut c = Circuit::new(&join(&parts));
        assert!(c.sim.bad_connection_list.is_empty());
        let info = run_to_frame(&mut c, ElmKind::ArduinoUno, 3, 400);
        c.assert_clean();
        assert_eq!(info[3], expected(3), "strip first: {strip_first}");
        let frames: u64 = info[2].trim_start_matches("frames = ").parse().unwrap();
        assert!(frames >= 4, "{}", info[2]);
    }
}

#[test]
fn the_esp32_drives_a_strip_through_rmt() {
    // IO4 is J3's eleventh post, (144, 176) for a board at (0, 0). 0.5 ms of
    // chip time a step: a frame is 40 steps. The strip runs from 3.3 V.
    let mut parts = vec![esp32(80_000)];
    parts.extend(strip_parts(3.3));
    parts.push(net((144, 176), "DATA", 16));
    let mut c = Circuit::new(&join(&parts));
    assert!(c.sim.bad_connection_list.is_empty());
    let info = run_to_frame(&mut c, ElmKind::Esp32c3DevKit, 5, 2000);
    c.assert_clean();
    assert_eq!(info[3], expected(5));
}

#[test]
fn an_unpowered_strip_decodes_nothing() {
    let mut parts = vec![uno(16_000)];
    parts.extend(strip_parts(0.0));
    parts.push(net((0, 112), "DATA", -16));
    let mut c = Circuit::new(&join(&parts));
    let info = run_to_frame(&mut c, ElmKind::ArduinoUno, 2, 400);
    assert_eq!(info[3], "LED 0-7: - - - - - - - -");
    assert_eq!(info[4], "unpowered");
}

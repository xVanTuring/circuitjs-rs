// SPDX-License-Identifier: GPL-2.0-or-later
//! The HX711 load-cell amplifier read by a sketch on the Uno.
//!
//! `hx711_uno.hex` is `hx711_uno.ino.txt`, compiled by arduino-cli
//! (`arduino:avr:uno` 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7). No HX711
//! library is installed, so the sketch carries a copy of the bogde library's
//! `read()`: wait for DOUT low, `shiftIn` three bytes, one to three more SCK
//! pulses for the next gain, sign extension; and its power-down (SCK left
//! high) and power-up (SCK low).

mod harness;

use circuit_core::avr;
use circuit_core::elm::ElmKind;
use harness::*;

const HX711_HEX: &str = include_str!("fixtures/hx711_uno.hex");

fn uno(hex: &str, cycles_per_step: u32) -> String {
    let img = avr::parse_hex(hex).expect("the fixture parses");
    format!(
        "217 0 0 176 240 0 {cycles_per_step} {} {}",
        img.start,
        avr::b64_encode(&img.bytes)
    )
}

/// A labelled net on a left-edge post at `p`.
fn net(p: (i32, i32), name: &str) -> String {
    format!("207 {} {} {} {} 0 {name}", p.0, p.1, p.0 - 16, p.1)
}

/// The Uno's digital pin `n` on its left header.
fn d(n: i32) -> (i32, i32) {
    (0, 16 + 16 * n)
}

/// The board and an HX711 at (-300, 0) — VCC, DT, SCK, GND down its left
/// edge — holding `grams` on its load cell at `scale` counts a gram and
/// `offset` counts with nothing on it. DT on D2, SCK on D3, 5 V on VCC.
fn board_and_hx711(cycles_per_step: u32, grams: f64, hx_first: bool) -> String {
    let mut parts = vec![
        uno(HX711_HEX, cycles_per_step),
        format!("248 -300 0 -76 48 0 {grams} 420 8000"),
    ];
    if hx_first {
        parts.reverse();
    }
    parts.extend([
        net((-300, 16), "DT"),
        net(d(2), "DT"),
        net((-300, 32), "SCK"),
        net(d(3), "SCK"),
        "R -300 0 -340 0 0 0 40 5 0 0 0.5".to_string(),
        gnd((-300, 48)),
    ]);
    join(&parts)
}

/// Run until the board has printed `lines` whole lines, or `limit` steps.
fn serial_lines(c: &mut Circuit, lines: usize, limit: u32) -> Vec<String> {
    let uno = c.elm(ElmKind::ArduinoUno);
    let mut text = String::new();
    for _ in 0..limit {
        c.run(1);
        let out = c.sim.elms[uno].take_serial().expect("a console");
        text.push_str(&String::from_utf8(out).unwrap());
        if text.matches("\r\n").count() >= lines {
            break;
        }
    }
    text.lines().map(str::to_string).collect()
}

/// "name ms value" or "name value" as its numbers.
fn numbers(line: &str) -> Vec<i64> {
    line.split(' ')
        .skip(1)
        .map(|f| f.parse().unwrap_or_else(|_| panic!("{line:?}")))
        .collect()
}

#[test]
fn a_sketch_reads_each_gain_powers_down_and_settles_again() {
    // 1000 g at 420 counts a gram on an offset of 8000: 428 000 counts on
    // channel A at gain 128, half that at gain 64. Channel B has nothing on
    // it and reads 0. The first conversion after power-up, or after the
    // chip comes back from power-down, is ready after the 400 ms settling
    // time the datasheet gives at 10 samples a second; after that one comes
    // every 100 ms. Coming back from power-down resets the chip to A128
    // even though the sketch's last read asked for B32, and the pulses of
    // that first read then pick B32 again.
    for (cycles_per_step, hx_first) in [(65536, false), (65536, true), (8000, false)] {
        let what = format!("{cycles_per_step} cycles a step, HX711 first: {hx_first}");
        let mut c = Circuit::new(&board_and_hx711(cycles_per_step, 1000.0, hx_first));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{what}: {:?}",
            c.sim.bad_connection_list
        );
        let lines = serial_lines(&mut c, 9, 5000);
        c.assert_clean();
        assert_eq!(lines.len(), 9, "{what}: {lines:?}");
        let first = numbers(&lines[0]);
        assert!(lines[0].starts_with("first "), "{what}: {lines:?}");
        assert!((398..=401).contains(&first[0]), "{what}: {}", lines[0]);
        assert_eq!(first[1], 428_000, "{what}");
        assert_eq!(lines[1], "A128 428000", "{what}");
        assert_eq!(lines[2], "A64 214000", "{what}");
        assert_eq!(lines[3], "B32 0", "{what}");
        assert_eq!(lines[4], "down 1", "{what}");
        let up = numbers(&lines[5]);
        assert!(lines[5].starts_with("up "), "{what}: {lines:?}");
        assert!((399..=401).contains(&up[0]), "{what}: {}", lines[5]);
        assert_eq!(up[1], 428_000, "{what}: reset to A128");
        assert_eq!(lines[6], "next 0", "{what}: B32 chosen again");
        assert_eq!(lines[7], "428000", "{what}");
        assert_eq!(lines[8], "428000", "{what}");
    }
}

#[test]
fn a_new_weight_comes_out_of_the_next_conversion_sign_extended() {
    let mut c = Circuit::new(&board_and_hx711(65536, 1000.0, false));
    serial_lines(&mut c, 8, 5000);
    let i = c.elm(ElmKind::Hx711);
    let mut ei = c.sim.elms[i].edit_info(0).expect("a weight row");
    assert_eq!(ei.name, "Weight (g)");
    // −25 g: 8000 − 25 × 420 = −2500, which the sketch rebuilds from the
    // 24 bits 0xFFF63C by filling the top byte with ones.
    ei.value = -25.0;
    c.sim.elms[i].set_edit_value(0, &ei, &mut c.sim.st);
    let lines = serial_lines(&mut c, 3, 5000);
    // The line under way may still be the old weight.
    assert_eq!(lines[1..], ["-2500", "-2500"], "{lines:?}");
    assert!(
        c.dump().contains("248 -300 0 -76 48 0 -25 420 8000"),
        "{}",
        c.dump()
    );
}

#[test]
fn an_unpowered_hx711_never_says_it_is_ready() {
    let body = board_and_hx711(65536, 1000.0, false)
        .replace("R -300 0 -340 0 0 0 40 5 0 0 0.5", "g -300 0 -340 0 0");
    let mut c = Circuit::new(&body);
    let lines = serial_lines(&mut c, 1, 300);
    c.assert_clean();
    assert!(lines.is_empty(), "{lines:?}");
    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Hx711)].get_info(&mut info);
    assert!(info.contains(&"unpowered".to_string()), "{info:?}");
}

#[test]
fn without_a_board_dout_rests_high_on_its_supply() {
    // Nothing clocks it: no conversion is ever read, DOUT drives high
    // (not ready) once powered, through a 10 kΩ load to ground.
    let body = join(&[
        "248 0 0 224 48 0 500 420 8000".to_string(),
        "R 0 0 -40 0 0 0 40 5 0 0 0.5".to_string(),
        res((0, 16), (-48, 16), 10_000.0),
        gnd((-48, 16)),
        gnd((0, 48)),
    ]);
    let mut c = Circuit::new(&body);
    c.run(20);
    c.assert_clean();
    assert!(c.v(0, 16) > 4.9, "DOUT {}", c.v(0, 16));
}

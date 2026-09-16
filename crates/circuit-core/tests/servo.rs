// SPDX-License-Identifier: GPL-2.0-or-later
//! The servo, wired into circuits: pulse width in, horn angle out.
//!
//! Two sources of pulses, measured two ways: a square-wave source, whose
//! edges the servo times between timesteps, and a sketch on the Uno, whose
//! pulses are far narrower than a step at 8000 cycles and are timed from the
//! board's cycle-stamped pin trace.

mod harness;

use circuit_core::avr;
use circuit_core::elm::ElmKind;
use harness::*;

/// The servo's info rows: name, angle, last pulse, and "unpowered" if so.
fn info(c: &Circuit) -> Vec<String> {
    let mut arr = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Servo)].get_info(&mut arr);
    arr
}

fn angle(c: &Circuit) -> f64 {
    let row = &info(c)[1];
    row.trim_start_matches("angle = ")
        .trim_end_matches('°')
        .parse()
        .unwrap_or_else(|_| panic!("no angle in {row:?}"))
}

/// A servo at (0, 0) — PWM (0, 0), V+ (0, 16), GND (0, 32) — on a 5 V rail,
/// with 50 Hz pulses of `duty` from a square-wave rail on PWM.
fn square_wave(duty: f64) -> String {
    format!(
        "223 0 0 112 32 0\n\
         R 0 0 -48 0 0 2 50 2.5 2.5 0 {duty}\n\
         R 0 16 -48 16 0 0 40 5 0 0 0.5\n\
         g 0 32 -48 32 0\n"
    )
}

#[test]
fn a_square_wave_sets_the_angle_from_its_high_time() {
    // 20 ms at 5 µs a step is 4000 steps; 9000 runs through two pulses. At
    // 5 µs a step the width is measured to a step, well under a degree:
    // stepped once, 1.5 ms read 92.7° (the Servo library's 1472 µs is 90°),
    // 2.0 ms 141.2° and 0.544 ms 0.1°.
    for (duty, expected) in [(0.075, 92.7), (0.1, 141.2), (0.0272, 0.1)] {
        let mut c = Circuit::new(&square_wave(duty));
        assert_eq!(angle(&c), 90.0, "a new servo sits at 90°");
        c.run(9000);
        c.assert_clean();
        assert!(
            (angle(&c) - expected).abs() < 0.3,
            "duty {duty}: {} (expected about {expected})",
            angle(&c)
        );
    }
}

#[test]
fn without_a_supply_the_horn_does_not_move() {
    let body = square_wave(0.1).replace("R 0 16 -48 16 0 0 40 5 0 0 0.5", "g 0 16 -48 16 0");
    let mut c = Circuit::new(&body);
    c.run(9000);
    assert_eq!(angle(&c), 90.0);
    assert_eq!(info(&c)[3], "unpowered");
}

/// `servo_pulse_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno`
/// 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7): ten 1000 µs pulses on D9, then
/// ten 2000 µs pulses, each about 20 ms apart, written out with
/// `delayMicroseconds` instead of the Servo library.
const SERVO_PULSE_HEX: &str = include_str!("fixtures/servo_pulse_uno.hex");

#[test]
fn a_sketchs_pulses_are_timed_from_the_pin_trace() {
    // At 8000 cycles a step one step is 500 µs of firmware, so a pulse is two
    // to four steps long and a voltage read at step ends would be off by a
    // quarter of the range. D9 (0, 160) goes straight to PWM.
    let img = avr::parse_hex(SERVO_PULSE_HEX).expect("the fixture parses");
    let body = format!(
        "217 0 0 176 240 0 8000 {} {}\n\
         223 -160 160 -48 192 0\n\
         w 0 160 -160 160 0\n\
         R -160 176 -208 176 0 0 40 5 0 0 0.5\n\
         g -160 192 -208 192 0\n",
        img.start,
        avr::b64_encode(&img.bytes)
    );
    let mut c = Circuit::new(&body);

    // Stepped once: the first pulse landed at step 3 and read 1.003 ms; later
    // ones read up to 1.009 ms, the difference being whether Timer0's
    // overflow interrupt fell inside the delay. The 2000 µs pulses start at
    // step 385 and read 2.015 ms (two overflows each).
    c.run(300);
    c.assert_clean();
    assert!((44.4..45.3).contains(&angle(&c)), "{:?}", info(&c));
    c.run(900 - 300);
    c.assert_clean();
    assert!((142.3..143.2).contains(&angle(&c)), "{:?}", info(&c));
}

/// `servo_lib_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7) against Servo 1.3.0: `attach(9)`, then
/// `write(0)`, `write(90)` and `write(180)` half a second apart.
const SERVO_LIB_HEX: &str = include_str!("fixtures/servo_lib_uno.hex");

#[test]
fn the_servo_library_puts_the_horn_where_write_asked() {
    // The library's pulses come from Timer1's compare interrupt, and it trims
    // them for the interrupt's own latency, so the widths land on the cycle:
    // stepped once at 65536 cycles a step (122 steps to half a second), 0.544
    // ms from step 14, 1.472 ms (now and then 1.473) from step 126 and 2.400
    // ms from step 248.
    let img = avr::parse_hex(SERVO_LIB_HEX).expect("the fixture parses");
    let body = format!(
        "217 0 0 176 240 0 65536 {} {}\n\
         223 -160 160 -48 192 0\n\
         w 0 160 -160 160 0\n\
         R -160 176 -208 176 0 0 40 5 0 0 0.5\n\
         g -160 192 -208 192 0\n",
        img.start,
        avr::b64_encode(&img.bytes)
    );
    let mut c = Circuit::new(&body);
    let mut done = 0;
    for (until, expected) in [(80, 0.0), (200, 90.0), (320, 180.0)] {
        c.run(until - done);
        done = until;
        c.assert_clean();
        assert!(
            (angle(&c) - expected).abs() <= 0.1,
            "write({expected}) at step {until}: {:?}",
            info(&c)
        );
    }
}

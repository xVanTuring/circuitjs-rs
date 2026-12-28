// SPDX-License-Identifier: GPL-2.0-or-later
//! Several LEDs in one part: the RGB LED and the LED bar graph, wired into
//! circuits.
//!
//! Each channel is an ordinary LED junction (the `default-led` diode model,
//! the one `LEDElm` and `SevenSegElm` use), so the currents here follow from
//! the same physics as a single LED: about 13 mA through 220 Ω from 5 V. What
//! is new, and what these tests pin, is the wiring of the package — which
//! posts are the anodes, what the common pin does — and the brightness the
//! part shows, which is the channel current averaged since the last frame so
//! that PWM reads as a dimmer light rather than as flicker.

mod harness;

use circuit_core::editor::render_headless;
use circuit_core::elm::ElmKind;
use harness::*;

/// An RGB LED anchored at (0, 0): its legs are R (0, 0), COM (16, 0),
/// G (32, 0) and B (48, 0), with the package above them.
const R: (i32, i32) = (0, 0);
const COM: (i32, i32) = (16, 0);
const G: (i32, i32) = (32, 0);
const B: (i32, i32) = (48, 0);
const POST_R: usize = 0;
const POST_COM: usize = 1;
const POST_G: usize = 2;
const POST_B: usize = 3;

/// Current flowing *into* the part at a post, which for an anode is the
/// channel's forward current.
fn current_in(c: &Circuit, elm: usize, post: usize) -> f64 {
    -c.sim.elms[elm].get_current_into_node(post)
}

/// The info panel's rows, which carry the averaged channel currents.
fn info(c: &Circuit, elm: usize) -> Vec<String> {
    let mut arr = vec![String::new(); 10];
    c.sim.elms[elm].get_info(&mut arr);
    arr
}

/// Read back a current the info panel printed with an SI prefix
/// ("12.9 mA", "3.1 µA", "0 A").
fn amps(row: &str) -> f64 {
    let text = row
        .split(" = ")
        .nth(1)
        .unwrap_or_else(|| panic!("no value in {row:?}"));
    let text = text.trim_end_matches('A').trim();
    let (number, scale) = match text.chars().last() {
        Some('m') => (&text[..text.len() - 1], 1e-3),
        Some('µ') | Some('u') => (&text[..text.len() - 'µ'.len_utf8()], 1e-6),
        Some('n') => (&text[..text.len() - 1], 1e-9),
        Some('p') => (&text[..text.len() - 1], 1e-12),
        Some('f') => (&text[..text.len() - 1], 1e-15),
        _ => (text, 1.0),
    };
    number
        .trim()
        .parse::<f64>()
        .unwrap_or_else(|_| panic!("not a number in {row:?}"))
        * scale
}

/// Red driven from a 5 V source through 220 Ω, green and blue tied to COM
/// through 1 kΩ, COM grounded. `common` is the part's last field.
fn red_from_five_volts(common: u8) -> String {
    join(&[
        format!("220 0 0 48 0 0 {common}"),
        res(R, (0, 64), 220.0),
        vsrc((0, 128), (0, 64), 5.0),
        gnd((0, 128)),
        wire(COM, (16, 128)),
        wire((16, 128), (0, 128)),
        res(G, (32, 128), 1000.0),
        wire((32, 128), (16, 128)),
        res(B, (48, 128), 1000.0),
        wire((48, 128), (32, 128)),
    ])
}

#[test]
fn a_common_cathode_rgb_led_lights_the_channel_that_is_driven() {
    let mut c = Circuit::new(&red_from_five_volts(0));
    c.run(200);
    c.assert_clean();
    let led = c.elm(ElmKind::RgbLed);

    // (5 V - about 2.1 V) / 220 Ω.
    let red = current_in(&c, led, POST_R);
    assert_between(red, 10e-3, 15e-3, "red channel current");
    assert!(
        current_in(&c, led, POST_G).abs() < 1e-9,
        "green is not driven"
    );
    assert!(
        current_in(&c, led, POST_B).abs() < 1e-9,
        "blue is not driven"
    );
    // Everything that went in through the anodes leaves through COM.
    assert_close(
        -current_in(&c, led, POST_COM),
        red,
        1e-9,
        "COM carries the sum",
    );
    assert!(max_kcl_residual(&c) < 1e-9, "KCL: {:?}", kcl_residual(&c));

    let rows = info(&c, led);
    assert_eq!(rows[0], "RGB LED (common cathode)");
    assert_close(amps(&rows[1]), red, 0.01, "the panel's red average");
    assert!(
        amps(&rows[2]).abs() < 1e-9 && amps(&rows[3]).abs() < 1e-9,
        "{rows:?}"
    );
}

#[test]
fn a_common_anode_rgb_led_needs_its_common_pin_high() {
    // COM on 5 V, each channel sunk to ground through 220 Ω: all three light.
    let common_anode = |common: u8| {
        join(&[
            format!("220 0 0 48 0 0 {common}"),
            wire(COM, (16, -64)),
            vsrc((64, -64), (16, -64), 5.0),
            gnd((64, -64)),
            res(R, (0, 64), 220.0),
            res(G, (32, 64), 220.0),
            res(B, (48, 64), 220.0),
            wire((0, 64), (32, 64)),
            wire((32, 64), (48, 64)),
            gnd((48, 64)),
        ])
    };

    let mut c = Circuit::new(&common_anode(1));
    c.run(200);
    c.assert_clean();
    let led = c.elm(ElmKind::RgbLed);
    for post in [POST_R, POST_G, POST_B] {
        // Current leaves the part at the cathode legs this time.
        assert_between(
            -current_in(&c, led, post),
            10e-3,
            15e-3,
            "channel sink current",
        );
    }
    assert!(max_kcl_residual(&c) < 1e-9);
    assert_eq!(info(&c, led)[0], "RGB LED (common anode)");

    // The same wiring with the part set to common cathode reverse-biases all
    // three junctions: nothing lights.
    let mut c = Circuit::new(&common_anode(0));
    c.run(200);
    c.assert_clean();
    let led = c.elm(ElmKind::RgbLed);
    for post in [POST_R, POST_G, POST_B] {
        assert!(current_in(&c, led, post).abs() < 1e-9);
    }
}

#[test]
fn the_brightness_is_the_average_current_since_the_last_frame() {
    // A 1 kHz square wave between 0 and 5 V on red: 200 timesteps a period at
    // the default 5 µs, so 2000 steps are ten whole periods at 50 % duty.
    let dc = {
        let mut c = Circuit::new(&red_from_five_volts(0));
        c.run(200);
        let led = c.elm(ElmKind::RgbLed);
        current_in(&c, led, POST_R)
    };
    let pwm = red_from_five_volts(0).replace(
        &vsrc((0, 128), (0, 64), 5.0),
        "v 0 128 0 64 0 2 1000 2.5 2.5 0 0.5",
    );
    let mut c = Circuit::new(&pwm);
    c.run(2000);
    c.assert_clean();
    let led = c.elm(ElmKind::RgbLed);
    let average = amps(&info(&c, led)[1]);
    assert_between(average / dc, 0.45, 0.55, "half the time at the DC current");

    // Drawing a frame starts a new average, but a frame with no timesteps
    // behind it keeps showing the last one rather than dropping to dark.
    let settings = c.sim.st.draw_settings(true);
    render_headless(&mut c.sim, &settings, None);
    assert_close(
        amps(&info(&c, led)[1]),
        average,
        1e-9,
        "shown until new steps arrive",
    );
    render_headless(&mut c.sim, &settings, None);
    assert_close(
        amps(&info(&c, led)[1]),
        average,
        1e-9,
        "a second empty frame",
    );
}

/// `rgb_led_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7).
const RGB_LED_HEX: &str = include_str!("fixtures/rgb_led_uno.hex");

#[test]
fn analog_write_dims_a_channel_of_an_rgb_led_on_the_uno() {
    // The Uno at (0, 0) has D9, D10 and D11 at (0, 160), (0, 176) and
    // (0, 192). Each goes left through 220 Ω and down to its leg of an RGB
    // LED whose legs sit at y = 256; COM goes to ground.
    let img = circuit_core::avr::parse_hex(RGB_LED_HEX).expect("the fixture parses");
    let circuit = format!(
        "217 0 0 176 240 0 8000 {} {}\n{}",
        img.start,
        circuit_core::avr::b64_encode(&img.bytes),
        join(&[
            "220 -160 256 -112 256 0 0".to_string(),
            res((0, 160), (-64, 160), 220.0),
            wire((-64, 160), (-160, 160)),
            wire((-160, 160), (-160, 256)),
            res((0, 176), (-64, 176), 220.0),
            wire((-64, 176), (-128, 176)),
            wire((-128, 176), (-128, 256)),
            res((0, 192), (-64, 192), 220.0),
            wire((-64, 192), (-112, 192)),
            wire((-112, 192), (-112, 256)),
            wire((-144, 256), (-144, 288)),
            gnd((-144, 288)),
        ])
    );
    let mut c = Circuit::new(&circuit);
    assert!(
        c.sim.bad_connection_list.is_empty(),
        "{:?}",
        c.sim.bad_connection_list
    );
    let led = c.elm(ElmKind::RgbLed);

    // setup() is done within a few timesteps; start a fresh average after it.
    c.run(20);
    let settings = c.sim.st.draw_settings(true);
    render_headless(&mut c.sim, &settings, None);

    // Timer1's PWM period is 32 640 cycles, 4.08 timesteps at 8000 cycles
    // each, so 4080 steps sample about a thousand periods at phases spread
    // evenly across them.
    c.run(4080);
    c.assert_clean();
    let rows = info(&c, led);
    let (red, green, blue) = (amps(&rows[1]), amps(&rows[2]), amps(&rows[3]));
    assert_between(red, 10e-3, 15e-3, "analogWrite(9, 255) is a plain HIGH");
    assert_between(
        green / red,
        0.22,
        0.28,
        "analogWrite(10, 64) is 25.1 % duty",
    );
    assert!(
        blue.abs() < 1e-9,
        "analogWrite(11, 0) is a plain LOW: {blue}"
    );
}

// ---------------------------------------------------------------------------
// LED bar graph
// ---------------------------------------------------------------------------

/// A bar graph anchored at (0, 0): segment `i`'s anode is at (0, 16 i) and
/// its cathode at (48, 16 i). Posts run A1..A10 then C1..C10.
fn anode(i: i32) -> (i32, i32) {
    (0, 16 * i)
}
fn cathode(i: i32) -> (i32, i32) {
    (48, 16 * i)
}

#[test]
fn the_bar_graph_lights_the_segments_whose_anodes_are_driven() {
    let mut parts = vec!["221 0 0 48 144 0 0".to_string()];
    // All ten cathodes on one ground rail, a wire between each pair of posts.
    for i in 0..9 {
        parts.push(wire(cathode(i), cathode(i + 1)));
    }
    parts.push(gnd(cathode(9)));
    // The first three anodes through 220 Ω each from one 5 V node.
    for i in 0..3 {
        parts.push(res(anode(i), (-64, 16 * i), 220.0));
    }
    parts.push(wire((-64, 0), (-64, 16)));
    parts.push(wire((-64, 16), (-64, 32)));
    parts.push(vsrc((-64, 96), (-64, 32), 5.0));
    parts.push(gnd((-64, 96)));

    let mut c = Circuit::new(&join(&parts));
    c.run(200);
    c.assert_clean();
    assert!(
        c.sim.bad_connection_list.is_empty(),
        "{:?}",
        c.sim.bad_connection_list
    );
    let bar = c.elm(ElmKind::LedBarGraph);
    assert_eq!(c.sim.elms[bar].post_count(), 20);

    for i in 0..10 {
        let forward = current_in(&c, bar, i);
        if i < 3 {
            assert_between(forward, 10e-3, 15e-3, &format!("segment {}", i + 1));
            assert_close(
                current_in(&c, bar, 10 + i),
                -forward,
                1e-9,
                "its current leaves at its own cathode",
            );
        } else {
            assert!(forward.abs() < 1e-9, "segment {} is dark: {forward}", i + 1);
        }
    }
    assert!(max_kcl_residual(&c) < 1e-9);

    let rows = info(&c, bar);
    assert_eq!(rows[0], "LED bar graph (red)");
    assert_eq!(rows[1], "lit: 1 2 3");
}

// ---------------------------------------------------------------------------
// 4-digit seven-segment display
// ---------------------------------------------------------------------------

/// A 4-digit display anchored at (0, 0): segment `s` (A..G, DP) at (0, 16 s)
/// on the left, digit `d`'s common pin at (176, 16 d) on the right.
fn segment(s: i32) -> (i32, i32) {
    (0, 16 * s)
}
fn digit(d: i32) -> (i32, i32) {
    (176, 16 * d)
}

#[test]
fn a_common_cathode_digit_lights_the_segments_driven_high() {
    // Segments B and C from 5 V through 220 Ω each, digit 2's cathode to
    // ground, the other digits left open: only digit 2 shows a "1", about
    // (5 - 2) / 220 = 13 mA a segment.
    let mut c = Circuit::new(&join(&[
        "239 0 0 176 112 0 0".to_string(),
        res(segment(1), (-64, 16), 220.0),
        res(segment(2), (-64, 32), 220.0),
        "R -64 16 -112 16 0 0 40 5 0 0 0.5".to_string(),
        wire((-64, 32), (-64, 16)),
        wire(digit(1), (208, 16)),
        gnd((208, 16)),
    ]));
    c.run(50);
    c.assert_clean();
    let d = c.elm(ElmKind::SevenSeg4);
    assert_between(current_in(&c, d, 1), 10e-3, 15e-3, "segment B");
    assert_between(current_in(&c, d, 2), 10e-3, 15e-3, "segment C");
    assert!(max_kcl_residual(&c) < 1e-9);
    let rows = info(&c, d);
    assert_eq!(rows[0], "4-digit 7-segment (common cathode)");
    assert_eq!(rows[1], "[ 1  ]");
}

#[test]
fn a_common_anode_digit_lights_the_segments_pulled_low() {
    // The same "1", now on digit 3: its common pin at 5 V, B and C to ground
    // through 220 Ω.
    let mut c = Circuit::new(&join(&[
        "239 0 0 176 112 0 1".to_string(),
        res(segment(1), (-64, 16), 220.0),
        res(segment(2), (-64, 32), 220.0),
        gnd((-64, 16)),
        wire((-64, 32), (-64, 16)),
        "R 176 32 224 32 0 0 40 5 0 0 0.5".to_string(),
    ]));
    c.run(50);
    let d = c.elm(ElmKind::SevenSeg4);
    assert_between(-current_in(&c, d, 1), 10e-3, 15e-3, "segment B");
    assert_eq!(info(&c, d)[1], "[  1 ]");
}

/// `sevseg4_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7): "12.34" multiplexed by hand,
/// segments on D2..D9, digits on D10..D13, 2 ms a digit.
const SEVSEG4_HEX: &str = include_str!("fixtures/sevseg4_uno.hex");

#[test]
fn a_sketch_multiplexes_four_digits() {
    // The display at (-400, 48): its segment posts line up with D2..D9
    // (y = 48..160), each reached through 220 Ω from a labelled net; its
    // digit posts (-224, 48..96) go to D10..D13 (y = 176..224) on labelled
    // nets. At 8000 cycles a step (0.5 ms) each digit is selected for four
    // steps in sixteen, so each lit segment averages a quarter of its
    // 13 mA: well above the 0.5 mA the info panel counts as lit, and the
    // unlit ones carry nothing.
    let img = circuit_core::avr::parse_hex(SEVSEG4_HEX).expect("the fixture parses");
    let mut parts = vec![
        format!(
            "217 0 0 176 240 0 8000 {} {}",
            img.start,
            circuit_core::avr::b64_encode(&img.bytes)
        ),
        "239 -400 48 -224 160 0 0".to_string(),
    ];
    for s in 0..8 {
        let y = 48 + 16 * s;
        parts.push(format!("207 0 {y} -16 {y} 0 S{s}"));
        parts.push(res((-400, y), (-464, y), 220.0));
        parts.push(format!("207 -464 {y} -480 {y} 0 S{s}"));
    }
    for d in 0..4 {
        let (y, pin_y) = (48 + 16 * d, 176 + 16 * d);
        parts.push(format!("207 -224 {y} -208 {y} 0 D{d}"));
        parts.push(format!("207 0 {pin_y} -16 {pin_y} 0 D{d}"));
    }
    let mut c = Circuit::new(&join(&parts));
    assert!(
        c.sim.bad_connection_list.is_empty(),
        "{:?}",
        c.sim.bad_connection_list
    );
    let d = c.elm(ElmKind::SevenSeg4);
    // 40 ms of firmware: ten times round the four digits.
    c.run(80);
    c.assert_clean();
    assert_eq!(info(&c, d)[1], "[12.34]");
}

#[test]
fn a_sketch_multiplexes_four_digits_at_large_timesteps() {
    // At 128 000 cycles/step (8 ms, one full 4-digit scan cycle of 4 × 2 ms),
    // sampling only the end-of-step solver current aliases onto one digit.
    // Replaying pin traces over the full step must still integrate all four
    // digits cleanly, regardless of element order.
    let img = circuit_core::avr::parse_hex(SEVSEG4_HEX).expect("the fixture parses");
    for (cycles, steps, display_first) in [
        (128_000, 10, false),
        (128_000, 10, true),
        (65_536, 15, false),
    ] {
        let uno = format!(
            "217 0 0 176 240 0 {cycles} {} {}",
            img.start,
            circuit_core::avr::b64_encode(&img.bytes)
        );
        let disp = "239 -400 48 -224 160 0 0".to_string();
        let mut parts = if display_first {
            vec![disp, uno]
        } else {
            vec![uno, disp]
        };
        for s in 0..8 {
            let y = 48 + 16 * s;
            parts.push(format!("207 0 {y} -16 {y} 0 S{s}"));
            parts.push(res((-400, y), (-464, y), 220.0));
            parts.push(format!("207 -464 {y} -480 {y} 0 S{s}"));
        }
        for d in 0..4 {
            let (y, pin_y) = (48 + 16 * d, 176 + 16 * d);
            parts.push(format!("207 -224 {y} -208 {y} 0 D{d}"));
            parts.push(format!("207 0 {pin_y} -16 {pin_y} 0 D{d}"));
        }
        let mut c = Circuit::new(&join(&parts));
        let d = c.elm(ElmKind::SevenSeg4);
        c.run(steps);
        c.assert_clean();
        assert_eq!(
            info(&c, d)[1],
            "[12.34]",
            "cycles={cycles}, display_first={display_first}"
        );
    }
}

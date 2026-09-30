// SPDX-License-Identifier: GPL-2.0-or-later
//! Parts worked by hand, pressed through the editor the way a click on the
//! canvas presses them, and read by sketches on the Uno.
//!
//! `keypad_uno.hex`, `encoder_uno.hex`, `pir_uno.hex` and
//! `joystick_uno.hex` are the `.ino.txt` sketches next
//! to them, compiled by arduino-cli (`arduino:avr:uno` 1.8.8, avr-gcc
//! 7.3.0-atmel3.6.1-arduino7).

mod harness;

use circuit_core::avr;
use circuit_core::editor::Editor;
use circuit_core::elm::ElmKind;
use harness::*;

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

/// Run `steps` steps and return what the board printed.
fn run_printing(c: &mut Circuit, steps: u32) -> String {
    let b = c.elm(ElmKind::ArduinoUno);
    let mut text = String::new();
    for _ in 0..steps {
        c.run(1);
        let out = c.sim.elms[b].take_serial().expect("a console");
        text.push_str(&String::from_utf8(out).unwrap());
    }
    text
}

// ---------------------------------------------------------------------------
// Keypad
// ---------------------------------------------------------------------------

const KEYPAD_HEX: &str = include_str!("fixtures/keypad_uno.hex");

/// The board and a keypad at (-300, 0) — R1..R4, C1..C4 down its left edge
/// — with R1..R4 on D9..D6 and C1..C4 on D5..D2.
fn board_and_keypad(keypad_first: bool) -> String {
    let mut parts = vec![uno(KEYPAD_HEX, 16_000), "243 -300 0 -144 112 0".to_string()];
    if keypad_first {
        parts.reverse();
    }
    for i in 0..4 {
        parts.push(net((-300, 16 * i), &format!("R{i}")));
        parts.push(net(d(9 - i), &format!("R{i}")));
        parts.push(net((-300, 64 + 16 * i), &format!("C{i}")));
        parts.push(net(d(5 - i), &format!("C{i}")));
    }
    join(&parts)
}

/// Where to press key (row, column) of the keypad at (-300, 0): the keys
/// start 40 right of the anchor and 4 above it, 28 apart.
fn key(r: i32, c: i32) -> (i32, i32) {
    (-300 + 40 + 28 * c + 12, -4 + 28 * r + 12)
}

#[test]
fn a_scanning_sketch_reads_each_key_pressed_on_the_canvas() {
    // Each column is driven low for a few microseconds of a 10 ms loop; the
    // rows are read inside that, in the same run of the core. 1 ms a step.
    for keypad_first in [false, true] {
        let mut c = Circuit::new(&board_and_keypad(keypad_first));
        assert!(c.sim.bad_connection_list.is_empty());
        let mut ed = Editor::new();
        assert_eq!(run_printing(&mut c, 30), "", "no key, nothing printed");
        for (r, col, legend) in [(1, 1, "5"), (3, 3, "D"), (0, 0, "1"), (3, 0, "*")] {
            let (x, y) = key(r, col);
            assert!(
                ed.press_part(&mut c.sim, x, y),
                "{legend} is under the pointer"
            );
            let held = run_printing(&mut c, 30);
            assert!(ed.release_part(&mut c.sim));
            let after = run_printing(&mut c, 30);
            assert_eq!(after, "", "letting go prints nothing");
            assert_eq!(held.trim_end(), legend, "keypad first: {keypad_first}");
        }
        c.assert_clean();
        assert!(!ed.can_undo(), "pressing keys is not an edit");
    }
}

#[test]
fn a_keypad_on_its_own_simulates_quietly() {
    let mut c = Circuit::new("243 0 0 156 112 0");
    let mut ed = Editor::new();
    assert!(ed.press_part(&mut c.sim, key(1, 1).0 + 300, key(1, 1).1));
    c.run(20);
    c.assert_clean();
}

#[test]
fn a_pressed_key_joins_its_row_to_its_column_in_the_circuit() {
    // A keypad at (0, 0): R2 at (0, 16), C2 at (0, 80). 5 V through 1 kΩ
    // into R2, and a 1 kΩ load from C2 to ground. Open, C2 only leaks
    // through the 1 GΩ of an open contact; with '5' pressed the 10 Ω contact
    // closes the divider: 5 V × 1000 / 2010.
    let body = join(&[
        "243 0 0 156 112 0".to_string(),
        "R -120 16 -160 16 0 0 40 5 0 0 0.5".to_string(),
        res((-120, 16), (0, 16), 1000.0),
        res((0, 80), (-48, 80), 1000.0),
        gnd((-48, 80)),
    ]);
    let mut c = Circuit::new(&body);
    c.run(5);
    assert!(c.v(0, 80) < 0.01, "open: {}", c.v(0, 80));
    let mut ed = Editor::new();
    assert!(ed.press_part(&mut c.sim, key(1, 1).0 + 300, key(1, 1).1));
    c.run(5);
    assert_close(c.v(0, 80), 5.0 * 1000.0 / 2010.0, 1e-3, "C2 with '5' down");
    assert!(ed.release_part(&mut c.sim));
    c.run(5);
    assert!(c.v(0, 80) < 0.01, "open again: {}", c.v(0, 80));
}

// ---------------------------------------------------------------------------
// Rotary encoder
// ---------------------------------------------------------------------------

const ENCODER_HEX: &str = include_str!("fixtures/encoder_uno.hex");

/// The board and an encoder at (-300, 200) — CLK, DT, SW, +, GND — with CLK
/// on D2, DT on D3, SW on D4, + on a 5 V rail.
fn board_and_encoder(cycles_per_step: u32) -> String {
    join(&[
        uno(ENCODER_HEX, cycles_per_step),
        "244 -300 200 -188 264 0".to_string(),
        net((-300, 200), "CLK"),
        net(d(2), "CLK"),
        net((-300, 216), "DT"),
        net(d(3), "DT"),
        net((-300, 232), "SW"),
        net(d(4), "SW"),
        "R -300 248 -340 248 0 0 40 5 0 0 0.5".to_string(),
        gnd((-300, 264)),
    ])
}

/// The knob's centre for the encoder at (-300, 200): 16 + 48 + 8 right of
/// the anchor, halfway down its 80-high body from 8 above it.
const KNOB: (i32, i32) = (-300 + 72, 200 - 8 + 40);

#[test]
fn turning_the_knob_on_the_canvas_moves_a_polling_sketchs_count() {
    // Each detent is four contact changes 2 ms apart. At 16 000 cycles a
    // step (1 ms) they are a couple of steps apart; at 400 000 (25 ms) a
    // whole detent is inside one step, timed on the board's clock.
    for cycles in [16_000, 400_000] {
        let mut c = Circuit::new(&board_and_encoder(cycles));
        assert!(c.sim.bad_connection_list.is_empty());
        let mut ed = Editor::new();
        run_printing(&mut c, 5);
        let right = (KNOB.0 + 15, KNOB.1);
        let left = (KNOB.0 - 15, KNOB.1);
        let mut text = String::new();
        for p in [right, right, right, left] {
            assert!(ed.press_part(&mut c.sim, p.0, p.1));
            ed.release_part(&mut c.sim);
            text.push_str(&run_printing(&mut c, 40));
        }
        // Push the knob in and let go.
        assert!(ed.press_part(&mut c.sim, KNOB.0, KNOB.1));
        text.push_str(&run_printing(&mut c, 5));
        ed.release_part(&mut c.sim);
        text.push_str(&run_printing(&mut c, 5));
        c.assert_clean();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            ["1", "2", "3", "2", "push"],
            "{cycles} cycles a step"
        );
        let mut info = vec![String::new(); 10];
        c.sim.elms[c.elm(ElmKind::RotaryEncoder)].get_info(&mut info);
        assert_eq!(info[1], "position = 2");
    }
}

#[test]
fn an_encoder_without_a_board_turns_on_the_simulation_clock() {
    // Only a 5 V rail, and a 1 kΩ load on CLK: the contact closes 2 ms after
    // the turn and opens again 4 ms after that.
    let body = join(&[
        "244 0 0 112 64 0".to_string(),
        "R 0 48 -40 48 0 0 40 5 0 0 0.5".to_string(),
        gnd((0, 64)),
        res((0, 0), (-48, 0), 100_000.0),
        gnd((-48, 0)),
    ]);
    let mut c = Circuit::new(&body);
    c.run(10);
    assert!(c.v(0, 0) > 4.0, "open, pulled up: {}", c.v(0, 0));
    let mut ed = Editor::new();
    assert!(ed.press_part(&mut c.sim, 72 + 15, -8 + 40));
    ed.release_part(&mut c.sim);
    c.run_for(0.003);
    assert!(c.v(0, 0) < 0.1, "closed at 3 ms: {}", c.v(0, 0));
    c.run_for(0.005);
    assert!(
        c.v(0, 0) > 4.0,
        "open again after the detent: {}",
        c.v(0, 0)
    );
}

// ---------------------------------------------------------------------------
// PIR motion sensor
// ---------------------------------------------------------------------------

/// A PIR module at (0, 0) — VCC, OUT, GND down its left edge — on a 5 V
/// rail, holding its output for `hold` seconds, with a 10 kΩ load on OUT.
fn pir_bench(hold: f64, retrigger: bool) -> String {
    join(&[
        format!("253 0 0 112 32 0 {hold} {}", u8::from(retrigger)),
        "R 0 0 -40 0 0 0 40 5 0 0 0.5".to_string(),
        gnd((0, 32)),
        res((0, 16), (-48, 16), 10_000.0),
        gnd((-48, 16)),
    ])
}

/// The sensor's dome, where a click is movement in front of it.
const PIR_DOME: (i32, i32) = (72, 16);

#[test]
fn movement_raises_the_pir_output_for_its_hold_time() {
    // 3.3 V through the module's 100 Ω into 10 kΩ: 3.3 × 10000 / 10100.
    let mut c = Circuit::new(&pir_bench(0.01, true));
    c.run(10);
    assert!(c.v(0, 16) < 0.01, "quiet: {}", c.v(0, 16));
    let mut ed = Editor::new();
    assert!(ed.press_part(&mut c.sim, PIR_DOME.0, PIR_DOME.1));
    ed.release_part(&mut c.sim);
    c.run_for(0.002);
    assert_close(c.v(0, 16), 3.3 * 10_000.0 / 10_100.0, 1e-3, "OUT held high");
    c.run_for(0.012);
    assert!(c.v(0, 16) < 0.01, "low after the hold: {}", c.v(0, 16));
    c.assert_clean();
    assert!(!ed.can_undo(), "movement is not an edit");
}

#[test]
fn a_retriggering_pir_stays_high_while_movement_goes_on() {
    for (retrigger, high_at_12ms) in [(true, true), (false, false)] {
        let mut c = Circuit::new(&pir_bench(0.01, retrigger));
        let mut ed = Editor::new();
        ed.press_part(&mut c.sim, PIR_DOME.0, PIR_DOME.1);
        c.run_for(0.006);
        // More movement 6 ms in: a retriggering module holds 10 ms from here.
        ed.press_part(&mut c.sim, PIR_DOME.0, PIR_DOME.1);
        c.run_for(0.006);
        assert_eq!(c.v(0, 16) > 1.5, high_at_12ms, "retrigger: {retrigger}");
    }
}

#[test]
fn an_unpowered_pir_stays_low() {
    let body = pir_bench(0.01, true).replace("40 5 0 0 0.5", "40 0 0 0 0.5");
    let mut c = Circuit::new(&body);
    let mut ed = Editor::new();
    ed.press_part(&mut c.sim, PIR_DOME.0, PIR_DOME.1);
    c.run_for(0.002);
    assert!(c.v(0, 16) < 0.01);
}

const PIR_HEX: &str = include_str!("fixtures/pir_uno.hex");

#[test]
fn a_sketch_sees_the_pir_on_a_digital_pin() {
    // OUT on D2 through a label; the module holds for 50 ms.
    let body = join(&[
        uno(PIR_HEX, 16_000),
        "253 -300 0 -188 32 0 0.05 1".to_string(),
        "R -300 0 -340 0 0 0 40 5 0 0 0.5".to_string(),
        gnd((-300, 32)),
        net((-300, 16), "PIR"),
        net(d(2), "PIR"),
    ]);
    let mut c = Circuit::with_options("$ 1 0.001 10.20027730826997 50 5 50 0.00000000005", &body);
    let mut ed = Editor::new();
    assert_eq!(run_printing(&mut c, 20), "clear\r\n");
    assert!(ed.press_part(&mut c.sim, -300 + 72, 16));
    let text = run_printing(&mut c, 100);
    assert_eq!(text, "motion\r\nclear\r\n");
}

// ---------------------------------------------------------------------------
// Joystick
// ---------------------------------------------------------------------------

/// A joystick at (0, 0) — GND, +5V, VRx, VRy, SW down its left edge — on a
/// 5 V rail, with SW pulled up through 10 kΩ from a second rail.
fn joystick_bench(extra: &str) -> String {
    join(&[
        format!("254 0 0 112 64 0 10000{extra}"),
        gnd((0, 0)),
        "R 0 16 -40 16 0 0 40 5 0 0 0.5".to_string(),
        res((0, 64), (-48, 64), 10_000.0),
        "R -48 64 -88 64 0 0 40 5 0 0 0.5".to_string(),
    ])
}

/// The middle of the stick, where a press pushes it in; a full deflection
/// is 28 pixels away.
const STICK: (i32, i32) = (72, 32);
const VRX: (i32, i32) = (0, 32);
const VRY: (i32, i32) = (0, 48);
const SW: (i32, i32) = (0, 64);

#[test]
fn the_joystick_rests_in_the_middle_and_follows_a_press() {
    let mut c = Circuit::new(&joystick_bench(""));
    c.run(2);
    assert_close(c.v(VRX.0, VRX.1), 2.5, 1e-6, "VRx at rest");
    assert_close(c.v(VRY.0, VRY.1), 2.5, 1e-6, "VRy at rest");
    // 1 GΩ open against the 10 kΩ pull-up.
    assert_close(c.v(SW.0, SW.1), 5.0, 1e-4, "SW open");
    let mut ed = Editor::new();
    // Hard right: the wiper at the +5V end, VRx a 1 Ω / 10 kΩ divider.
    assert!(ed.press_part(&mut c.sim, STICK.0 + 28, STICK.1));
    c.run(2);
    assert_close(
        c.v(VRX.0, VRX.1),
        5.0 * 10_000.0 / 10_001.0,
        1e-9,
        "VRx full right",
    );
    assert_close(c.v(VRY.0, VRY.1), 2.5, 1e-6, "VRy untouched");
    ed.release_part(&mut c.sim);
    c.run(2);
    assert_close(c.v(VRX.0, VRX.1), 2.5, 1e-6, "sprung back");
    // Half way up and half way left.
    assert!(ed.press_part(&mut c.sim, STICK.0 - 14, STICK.1 - 14));
    c.run(2);
    assert_close(c.v(VRX.0, VRX.1), 1.25, 1e-6, "VRx half left");
    assert_close(c.v(VRY.0, VRY.1), 3.75, 1e-6, "VRy half up");
    // The currents it reports balance at every node.
    assert!(max_kcl_residual(&c) < 1e-9, "{:?}", kcl_residual(&c));
    ed.release_part(&mut c.sim);
    c.assert_clean();
    assert!(!ed.can_undo(), "moving the stick is not an edit");
}

#[test]
fn pushing_the_stick_in_closes_sw_to_ground() {
    let mut c = Circuit::new(&joystick_bench(""));
    let mut ed = Editor::new();
    assert!(ed.press_part(&mut c.sim, STICK.0 + 3, STICK.1 - 2));
    c.run(2);
    // 10 Ω against the 10 kΩ pull-up.
    assert_close(c.v(SW.0, SW.1), 5.0 * 10.0 / 10_010.0, 1e-6, "SW closed");
    assert_close(c.v(VRX.0, VRX.1), 2.5, 1e-6, "pushing in does not tilt it");
    ed.release_part(&mut c.sim);
    c.run(2);
    assert_close(c.v(SW.0, SW.1), 5.0, 1e-4, "SW open again");
    assert!(!ed.press_part(&mut c.sim, 0, 0), "a post is not the stick");
}

#[test]
fn the_joystick_keeps_its_resistance_through_a_save() {
    let c = Circuit::new(&joystick_bench("").replace(" 10000\n", " 4700\n"));
    let i = c.elm(ElmKind::Joystick);
    assert_eq!(c.sim.elms[i].dump(), "254 0 0 112 64 0 4700");
    assert!(
        panel(&c, i).iter().any(|l| l.contains("4.7 k")),
        "{:?}",
        panel(&c, i)
    );
}

const JOYSTICK_HEX: &str = include_str!("fixtures/joystick_uno.hex");

#[test]
fn a_sketch_reads_the_joystick_on_a0_a1_and_d2() {
    // On a 5 V rail (the Uno's 5V and GND posts are labels only, like the
    // other boards'); VRx, VRy and SW on A0, A1 and D2 through labels.
    let at = |y: i32| (400, y);
    let right = |y: i32, name: &str| format!("207 176 {y} 192 {y} 0 {name}");
    let body = join(&[
        uno(JOYSTICK_HEX, 16_000),
        "254 400 0 512 64 0 10000".to_string(),
        gnd(at(0)),
        "R 400 16 360 16 0 0 40 5 0 0 0.5".to_string(),
        net(at(32), "X"),
        net(at(48), "Y"),
        net(at(64), "SW"),
        right(32, "X"),
        right(48, "Y"),
        net(d(2), "SW"),
    ]);
    let mut c = Circuit::with_options("$ 1 0.001 10.20027730826997 50 5 50 0.00000000005", &body);
    assert!(c.sim.bad_connection_list.is_empty());
    let stick = (400 + 72, 32);
    let mut ed = Editor::new();
    let last_line = |text: &str| text.lines().last().unwrap_or("").to_string();
    let rest = last_line(&run_printing(&mut c, 50));
    assert!(rest == "511 511 1" || rest == "512 512 1", "{rest}");
    assert!(ed.press_part(&mut c.sim, stick.0 + 28, stick.1 + 28));
    let pushed = last_line(&run_printing(&mut c, 50));
    assert_eq!(pushed, "1023 0 1", "right and down");
    ed.release_part(&mut c.sim);
    assert!(ed.press_part(&mut c.sim, stick.0, stick.1));
    let clicked = last_line(&run_printing(&mut c, 50));
    assert!(clicked.ends_with(" 0"), "SW pressed reads low: {clicked}");
    ed.release_part(&mut c.sim);
    c.assert_clean();
}

// ---------------------------------------------------------------------------
// Sensor modules with AO and DO
// ---------------------------------------------------------------------------

/// A module at (0, 0) — VCC, GND, DO, AO down its left edge — on a 5 V rail:
/// an MQ-2 reading 20 % against a 50 % threshold.
const SENSOR: &str = "258 0 0 128 48 0 0 0.2 0.5 1";
/// The sensor head, where a press is a strong stimulus.
const SENSOR_HEAD: (i32, i32) = (102, 24);
const SENSOR_DO: (i32, i32) = (0, 32);
const SENSOR_AO: (i32, i32) = (0, 48);

#[test]
fn a_sensor_module_puts_its_reading_on_ao_and_the_comparison_on_do() {
    let body = join(&[
        SENSOR.to_string(),
        "R 0 0 -40 0 0 0 40 5 0 0 0.5".to_string(),
        gnd((0, 16)),
    ]);
    let mut c = Circuit::new(&body);
    c.run(2);
    assert_close(c.v(SENSOR_AO.0, SENSOR_AO.1), 1.0, 1e-6, "AO at 20 %");
    // The 10 kΩ pull-up against the comparator's 1 GΩ off state.
    assert_close(
        c.v(SENSOR_DO.0, SENSOR_DO.1),
        5.0,
        1e-4,
        "DO high below the threshold",
    );
    let mut ed = Editor::new();
    assert!(ed.press_part(&mut c.sim, SENSOR_HEAD.0, SENSOR_HEAD.1));
    c.run(2);
    // The lower half of the divider bottoms out at 1 GΩ, not open.
    assert_close(c.v(SENSOR_AO.0, SENSOR_AO.1), 5.0, 1e-4, "AO at full scale");
    // The comparator's 100 Ω against the pull-up.
    assert_close(
        c.v(SENSOR_DO.0, SENSOR_DO.1),
        5.0 * 100.0 / 10_100.0,
        1e-6,
        "DO low",
    );
    assert!(max_kcl_residual(&c) < 1e-9, "{:?}", kcl_residual(&c));
    ed.release_part(&mut c.sim);
    c.run(2);
    assert_close(c.v(SENSOR_AO.0, SENSOR_AO.1), 1.0, 1e-6, "back to 20 %");
    c.assert_clean();
    assert!(!ed.can_undo(), "a stimulus is not an edit");
}

#[test]
fn a_sketch_reads_a_sensor_modules_ao_and_do() {
    // The joystick sketch prints A0, A1 and D2: AO on A0 and A1, DO on D2.
    let right = |y: i32, name: &str| format!("207 176 {y} 192 {y} 0 {name}");
    let at = |y: i32| (400, y);
    let body = join(&[
        uno(JOYSTICK_HEX, 16_000),
        SENSOR.replace("258 0 0 128 48", "258 400 0 528 48"),
        "R 400 0 360 0 0 0 40 5 0 0 0.5".to_string(),
        gnd(at(16)),
        net(at(32), "DO"),
        net(at(48), "AO"),
        right(32, "AO"),
        right(48, "AO"),
        net(d(2), "DO"),
    ]);
    let mut c = Circuit::with_options("$ 1 0.001 10.20027730826997 50 5 50 0.00000000005", &body);
    assert!(c.sim.bad_connection_list.is_empty());
    let last_line = |text: &str| text.lines().last().unwrap_or("").to_string();
    // 1 V of 5 V: 204.6 counts.
    let quiet = last_line(&run_printing(&mut c, 50));
    assert_eq!(quiet, "204 204 1");
    let mut ed = Editor::new();
    assert!(ed.press_part(&mut c.sim, 400 + SENSOR_HEAD.0, SENSOR_HEAD.1));
    let alarm = last_line(&run_printing(&mut c, 50));
    assert_eq!(alarm, "1023 1023 0");
    c.assert_clean();
}

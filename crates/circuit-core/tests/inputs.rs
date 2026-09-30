// SPDX-License-Identifier: GPL-2.0-or-later
//! Parts worked by hand, pressed through the editor the way a click on the
//! canvas presses them, and read by sketches on the Uno.
//!
//! `keypad_uno.hex` and `encoder_uno.hex` are the `.ino.txt` sketches next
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

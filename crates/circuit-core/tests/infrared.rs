// SPDX-License-Identifier: GPL-2.0-or-later
//! The IR receiver and its remote: buttons pressed through the editor the
//! way a click on the canvas presses them, decoded by a sketch on the Uno.
//!
//! `ir_nec_uno.hex` is `ir_nec_uno.ino.txt`, compiled by arduino-cli
//! (`arduino:avr:uno` 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7). No IRremote
//! library is installed, so the sketch decodes NEC by hand: an INT0
//! interrupt on each edge of D2 notes the width of the level before it with
//! `micros()`, and after 20 ms of quiet `loop()` checks the widths against
//! the protocol's 9 ms / 4.5 ms lead, 562.5 µs marks and 562.5 or 1687.5 µs
//! spaces, and the 9 ms / 2.25 ms repeat code.

mod harness;

use circuit_core::avr;
use circuit_core::editor::Editor;
use circuit_core::elm::ElmKind;
use harness::*;

const IR_HEX: &str = include_str!("fixtures/ir_nec_uno.hex");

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

/// The board and the receiver at (-300, 0) — OUT, GND, VCC down its left
/// edge — sending as `address`, with OUT on D2 and 5 V on VCC.
fn board_and_receiver(cycles_per_step: u32, address: u8, receiver_first: bool) -> String {
    let mut parts = vec![
        uno(IR_HEX, cycles_per_step),
        format!("249 -300 0 -122 32 0 {address}"),
    ];
    if receiver_first {
        parts.reverse();
    }
    parts.extend([
        net((-300, 0), "IR"),
        net(d(2), "IR"),
        "R -300 32 -340 32 0 0 40 5 0 0 0.5".to_string(),
        gnd((-300, 16)),
    ]);
    join(&parts)
}

/// Where to press key (row, column) of the remote beside a receiver at
/// (`x`, `y`): the keys start 84 right of the anchor and 4 below it, 30
/// apart across and 24 down.
fn key_at(x: i32, y: i32, r: i32, c: i32) -> (i32, i32) {
    (x + 84 + 30 * c + 5, y + 4 + 24 * r + 5)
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

/// Steps of `cycles_per_step` 16 MHz cycles that cover `ms` milliseconds.
fn steps_for(ms: u32, cycles_per_step: u32) -> u32 {
    (ms as u64 * 16_000 / cycles_per_step as u64) as u32 + 1
}

#[test]
fn a_sketch_decodes_the_buttons_pressed_on_the_remote_and_a_repeat() {
    // A click (press and let go) sends one frame, 68 ms long; a button held
    // for 300 ms sends its frame and repeat codes 108 and 216 ms after the
    // frame began. Whatever the step, the edges fall on the board's clock:
    // at 65536 cycles a step (4 ms) a 562.5 µs burst is inside one step.
    for (cycles_per_step, receiver_first) in [(65536, false), (65536, true), (8000, false)] {
        let what = format!("{cycles_per_step} cycles a step, receiver first: {receiver_first}");
        let mut c = Circuit::new(&board_and_receiver(cycles_per_step, 0, receiver_first));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{what}: {:?}",
            c.sim.bad_connection_list
        );
        let mut ed = Editor::new();
        let mut text = run_printing(&mut c, steps_for(50, cycles_per_step));
        assert_eq!(text, "", "{what}: nothing pressed, nothing decoded");

        // CH- (row 0, column 0), clicked.
        let (x, y) = key_at(-300, 0, 0, 0);
        assert!(ed.press_part(&mut c.sim, x, y), "{what}");
        assert!(ed.release_part(&mut c.sim));
        text.push_str(&run_printing(&mut c, steps_for(150, cycles_per_step)));

        // 5 (row 5, column 1), held 300 ms.
        let (x, y) = key_at(-300, 0, 5, 1);
        assert!(ed.press_part(&mut c.sim, x, y), "{what}");
        text.push_str(&run_printing(&mut c, steps_for(300, cycles_per_step)));
        assert!(ed.release_part(&mut c.sim));
        text.push_str(&run_printing(&mut c, steps_for(150, cycles_per_step)));

        // EQ (row 2, column 2), clicked.
        let (x, y) = key_at(-300, 0, 2, 2);
        assert!(ed.press_part(&mut c.sim, x, y), "{what}");
        assert!(ed.release_part(&mut c.sim));
        text.push_str(&run_printing(&mut c, steps_for(150, cycles_per_step)));

        c.assert_clean();
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            ["NEC 00 45", "NEC 00 1C", "REPEAT", "REPEAT", "NEC 00 09"],
            "{what}"
        );
        assert!(!ed.can_undo(), "pressing buttons is not an edit");
        let mut info = vec![String::new(); 10];
        c.sim.elms[c.elm(ElmKind::IrReceiver)].get_info(&mut info);
        assert_eq!(info[3], "frames = 3, repeats = 2", "{what}");
    }
}

#[test]
fn the_address_in_the_dialog_is_the_one_sent_and_quick_clicks_all_arrive() {
    // 9 (row 6, column 2) is command 0x4A and 8 (row 6, column 1) is 0x52,
    // clicked one after the other between two steps: the second frame
    // waits for the remote's next 108 ms slot, so the sketch sees both.
    let mut c = Circuit::new(&board_and_receiver(65536, 0x04, false));
    let mut ed = Editor::new();
    run_printing(&mut c, 10);
    for (r, col) in [(6, 2), (6, 1)] {
        let (x, y) = key_at(-300, 0, r, col);
        assert!(ed.press_part(&mut c.sim, x, y));
        assert!(ed.release_part(&mut c.sim));
    }
    let text = run_printing(&mut c, 60);
    assert_eq!(text.lines().collect::<Vec<_>>(), ["NEC 04 4A", "NEC 04 52"]);
}

#[test]
fn without_a_board_out_follows_the_frame_on_the_simulation_clock() {
    // The receiver alone with a 5 V supply, 5 µs a step: OUT (pulled up
    // inside) goes low for the 9 ms lead burst, high for the 4.5 ms space,
    // and low again for the first bit's mark.
    let body = join(&[
        "249 0 0 178 32 0 0".to_string(),
        "R 0 32 -40 32 0 0 40 5 0 0 0.5".to_string(),
        gnd((0, 16)),
    ]);
    let mut c = Circuit::new(&body);
    c.run(10);
    assert!(c.v(0, 0) > 4.9, "idle high: {}", c.v(0, 0));
    let mut ed = Editor::new();
    let (x, y) = key_at(0, 0, 0, 1);
    assert!(ed.press_part(&mut c.sim, x, y));
    assert!(ed.release_part(&mut c.sim));
    let pressed = c.sim.st.t;
    c.run_for(0.001);
    assert!(c.v(0, 0) < 0.1, "lead burst: {}", c.v(0, 0));
    c.run_until(pressed + 0.0091);
    assert!(c.v(0, 0) > 4.9, "lead space: {}", c.v(0, 0));
    c.run_until(pressed + 0.0137);
    assert!(c.v(0, 0) < 0.1, "first mark: {}", c.v(0, 0));
    c.run_until(pressed + 0.08);
    assert!(c.v(0, 0) > 4.9, "done: {}", c.v(0, 0));
    c.assert_clean();
}

#[test]
fn an_unpowered_receiver_hears_nothing() {
    let body = board_and_receiver(65536, 0, false)
        .replace("R -300 32 -340 32 0 0 40 5 0 0 0.5", "g -300 32 -340 32 0");
    let mut c = Circuit::new(&body);
    let mut ed = Editor::new();
    run_printing(&mut c, 10);
    let (x, y) = key_at(-300, 0, 0, 0);
    assert!(ed.press_part(&mut c.sim, x, y));
    assert!(ed.release_part(&mut c.sim));
    let text = run_printing(&mut c, 40);
    assert_eq!(text, "");
}

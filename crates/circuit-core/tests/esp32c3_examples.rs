// SPDX-License-Identifier: GPL-2.0-or-later
//! The shipped ESP32-C3 example (`assets/esp32/`) still does what it claims.
//!
//! Like the Arduino examples (`arduino_examples.rs`), this circuit is what a
//! reader opens from the front-end's menu, so it is part of the deliverable:
//! it is loaded, run, and checked against what its sketch says it does. It
//! carries the compiled firmware, so this also pins the chain the example
//! travels — sketch → `arduino-cli` for `esp32:esp32:esp32c3` → application
//! image → packed flash in base64 in the circuit file → the board's flash →
//! the pins, the I²C bus and the LCD it is wired to.
//!
//! Regenerating it is `node scripts/build-esp32-examples.mjs` (see its
//! header). The board runs 640_000 clock ticks a timestep, 4 ms of firmware,
//! about what the Uno's LCD examples carry: `lcd.init()`'s wait of about a
//! second is then some 250 steps, which the front-end's default speed runs in
//! under two seconds.

mod harness;

use circuit_core::editor::Editor;
use circuit_core::elm::ElmKind;
use harness::*;

const BUTTON_LCD: &str = include_str!("../../../assets/esp32/button-lcd.txt");

/// IO2's LED: the pin, a 330 Ω resistor, then the LED's anode at (96, 64). A
/// lit LED holds its anode at its forward drop, about 1.7 V here; an unlit
/// one sits at the pin's 0 V.
const LED_ANODE: (i32, i32) = (96, 64);
const LIT_V: f64 = 1.0;

fn serial_out(c: &mut Circuit, board: usize) -> String {
    String::from_utf8(c.sim.elms[board].take_serial().unwrap()).unwrap()
}

/// The board's RGB LED row of its info panel.
fn rgb_led(c: &Circuit, board: usize) -> String {
    let mut info = vec![String::new(); 8];
    c.sim.elms[board].get_info(&mut info);
    info[4].clone()
}

/// Hold the push button for `steps` timesteps, then let it spring back and
/// run `after` more.
fn click(c: &mut Circuit, ed: &mut Editor, steps: u32, after: u32) {
    let switch = c.elms(ElmKind::Switch)[0];
    assert!(ed.press_switch(&mut c.sim, switch));
    c.sim.analyze_circuit();
    c.run(steps);
    assert!(ed.release_switch(&mut c.sim), "the button springs back");
    c.sim.analyze_circuit();
    c.run(after);
    c.assert_clean();
}

#[test]
fn the_button_lcd_example_counts_presses_and_steps_the_rgb_led() {
    let mut c = Circuit::new(BUTTON_LCD);
    assert!(
        c.sim.bad_connection_list.is_empty(),
        "bad connections at {:?}",
        c.sim.bad_connection_list
    );
    let board = c.elm(ElmKind::Esp32c3DevKit);
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    let mut ed = Editor::new();

    // Boot (about 50 ms), then setup(): lcd.init() waits about a second
    // before the panel takes text. By 1.4 s (350 steps) the greeting is up and
    // the first loop() has set the RGB LED to its first step, red.
    c.run(350);
    c.assert_clean();
    assert_eq!(serial_out(&mut c, board), "ready: press the button\r\n");
    assert_eq!(panel(&c, lcd), vec!["ESP32-C3        ", "presses: 0      "]);
    assert!(c.v(LED_ANODE.0, LED_ANODE.1) < LIT_V, "the LED starts off");
    assert_eq!(rgb_led(&c, board), "RGB LED: 40 0 0");

    // A 40 ms press: the loop sees the pin fall, counts it, turns the LED on
    // and rewrites the count on the panel.
    click(&mut c, &mut ed, 10, 15);
    assert_eq!(serial_out(&mut c, board), "press 1: LED on\n");
    assert_eq!(panel(&c, lcd), vec!["ESP32-C3        ", "presses: 1      "]);
    assert!(c.v(LED_ANODE.0, LED_ANODE.1) > LIT_V, "the LED is on");

    // A click one timestep long, as a browser can deliver it: the loop
    // polls every millisecond, so 4 ms of low is seen.
    click(&mut c, &mut ed, 1, 15);
    assert_eq!(serial_out(&mut c, board), "press 2: LED off\n");
    assert_eq!(panel(&c, lcd)[1], "presses: 2      ");
    assert!(c.v(LED_ANODE.0, LED_ANODE.1) < LIT_V, "the LED is off");

    // A second on from the first colour, the RGB LED has moved to green.
    c.run(250);
    assert_eq!(rgb_led(&c, board), "RGB LED: 0 40 0");
}

#[test]
fn the_example_saves_and_loads_as_itself() {
    let c = Circuit::new(BUTTON_LCD);
    let text = c.dump();
    assert_eq!(
        text,
        Circuit::from_text(&text).dump(),
        "dump is a fixed point"
    );
}

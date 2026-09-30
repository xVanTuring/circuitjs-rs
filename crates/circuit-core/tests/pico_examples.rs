// SPDX-License-Identifier: GPL-2.0-or-later
//! The shipped Raspberry Pi Pico example (`assets/pico/`) still does what it
//! claims.
//!
//! Like the Arduino and ESP32 examples, this circuit is what a reader opens
//! from the front-end's menu, so it is part of the deliverable: it is
//! loaded, run, and checked against what its sketch says it does. It carries
//! the compiled firmware, so this also pins the chain the example travels —
//! sketch → `arduino-cli` for `rp2040:rp2040:rpipico` → raw flash image →
//! packed flash in base64 in the circuit file → the board's flash → the pins,
//! the ADC, the I²C bus and the LCD it is wired to.
//!
//! Regenerating it is `node scripts/build-pico-examples.mjs` (see its
//! header). The board runs 4 ms of firmware a timestep, as the ESP32-C3's
//! example does: `lcd.init()`'s wait of about a second is then some 250
//! steps, which the front-end's default speed runs in under two seconds.

mod harness;

use circuit_core::editor::Editor;
use circuit_core::elm::ElmKind;
use harness::*;

const BUTTON_LCD: &str = include_str!("../../../assets/pico/button-lcd.txt");

/// GP16's LED: the pin, a 330 Ω resistor, then the LED's anode at
/// (384, 320). A lit LED holds its anode at its forward drop; an unlit one
/// sits at the pin's 0 V.
const LED_ANODE: (i32, i32) = (384, 320);
const LIT_V: f64 = 1.0;

fn serial_out(c: &mut Circuit, board: usize) -> String {
    String::from_utf8(c.sim.elms[board].take_serial().unwrap()).unwrap()
}

/// The board's clock and on-board LED row of its info panel.
fn led_row(c: &Circuit, board: usize) -> String {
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
fn the_button_lcd_example_counts_presses_and_reads_the_pot() {
    let mut c = Circuit::new(BUTTON_LCD);
    assert!(
        c.sim.bad_connection_list.is_empty(),
        "bad connections at {:?}",
        c.sim.bad_connection_list
    );
    let board = c.elm(ElmKind::RaspberryPiPico);
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    let mut ed = Editor::new();

    // Boot, then setup(): lcd.init() waits about a second before the panel
    // takes text. By 1.4 s (350 steps) the greeting is up and loop() has
    // shown the pot: half of 3.3 V is 2048 of 4096, 512 at analogRead's
    // default 10 bits.
    c.run(350);
    c.assert_clean();
    assert_eq!(serial_out(&mut c, board), "ready: press the button\r\n");
    assert_eq!(panel(&c, lcd), vec!["Pico  pot:  512 ", "presses: 0      "]);
    assert!(c.v(LED_ANODE.0, LED_ANODE.1) < LIT_V, "the LED starts off");

    // A 40 ms press: the loop sees the pin fall, counts it, turns the LED on
    // and rewrites the count on the panel.
    click(&mut c, &mut ed, 10, 15);
    assert_eq!(serial_out(&mut c, board), "press 1: LED on\n");
    assert!(c.v(LED_ANODE.0, LED_ANODE.1) > LIT_V, "the LED is lit");
    assert_eq!(panel(&c, lcd)[1], "presses: 1      ");

    // A second press turns it off again.
    click(&mut c, &mut ed, 10, 15);
    assert_eq!(serial_out(&mut c, board), "press 2: LED off\n");
    assert!(c.v(LED_ANODE.0, LED_ANODE.1) < LIT_V);
    assert_eq!(panel(&c, lcd)[1], "presses: 2      ");

    // The on-board LED changes every 500 ms: 125 steps.
    let before = led_row(&c, board);
    c.run(125);
    assert_ne!(led_row(&c, board), before, "{before}");
}

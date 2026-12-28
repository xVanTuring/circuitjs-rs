// SPDX-License-Identifier: GPL-2.0-or-later
//! The shipped Arduino examples (`assets/arduino/`) still do what they claim.
//!
//! These circuits are what a reader opens from the front-end's menu, so they
//! are part of the deliverable, not just documentation: each one is loaded,
//! run, and checked against what its sketch is supposed to do. The circuits
//! carry the compiled firmware, so this also pins the whole chain the examples
//! travel — sketch → `arduino-cli` → Intel HEX → base64 in the circuit file →
//! the element's flash → the pins the board is wired to.
//!
//! Regenerating them is `node scripts/build-arduino-examples.mjs` (see its
//! header); the board file's `cycles_per_step` is 8_000, so every timestep is
//! 8_000 cycles of firmware — about what 16 MHz does in real time here, which
//! is what makes a `delay(150)` a 150 ms flash on the screen. The LCD example
//! runs on a board of its own at 65_536; its test says why.

mod harness;

use circuit_core::editor::Editor;
use circuit_core::elm::ElmKind;
use harness::*;

const LED_CHASE: &str = include_str!("../../../assets/arduino/led-chase.txt");
const BUTTON_LED: &str = include_str!("../../../assets/arduino/button-led.txt");
const SERIAL_ECHO: &str = include_str!("../../../assets/arduino/serial-echo.txt");
const LCD_HELLO: &str = include_str!("../../../assets/arduino/lcd-hello.txt");
const SERIAL_LCD: &str = include_str!("../../../assets/arduino/serial-lcd.txt");
const NEOPIXEL_RAINBOW: &str = include_str!("../../../assets/arduino/neopixel-rainbow.txt");
const KEYPAD_SERIAL: &str = include_str!("../../../assets/arduino/keypad-serial.txt");
const ENCODER_SERIAL: &str = include_str!("../../../assets/arduino/encoder-serial.txt");
const SERIAL_LINK: &str = include_str!("../../../assets/arduino/serial-link.txt");
const JOYSTICK_MOTOR: &str = include_str!("../../../assets/arduino/joystick-motor.txt");
const MAX7219_CLOCK: &str = include_str!("../../../assets/arduino/max7219-clock.txt");
const SH1107_OLED: &str = include_str!("../../../assets/arduino/sh1107-oled.txt");
const OLED_SSD1306: &str = include_str!("../../../assets/arduino/oled-ssd1306.txt");
const TM1637_TIMER: &str = include_str!("../../../assets/arduino/tm1637-timer.txt");
const SERVO_SWEEP: &str = include_str!("../../../assets/arduino/servo-sweep.txt");
const DHT22_LCD: &str = include_str!("../../../assets/arduino/dht22-lcd.txt");

/// The six LED anodes, one per row: D2, D4, D6, D8, D10 and D12, each behind a
/// 330 Ω resistor. A lit LED holds its anode at its forward drop (about
/// 2.1 V); an unlit one is pulled to 0 V by the pin driving low, so 1 V
/// separates them cleanly.
const LED_ANODES: [(i32, i32); 6] = [
    (96, 48),
    (96, 80),
    (96, 112),
    (96, 144),
    (96, 176),
    (96, 208),
];
const LIT_V: f64 = 1.0;

/// A hand-written circuit must not leave a post in the middle of a wire: the
/// editor splits the wire when you draw it that way, but a file that lands one
/// there is disconnected (and drawn with a warning dot) in the original too.
fn assert_wiring_is_clean(c: &Circuit) {
    assert!(
        c.sim.bad_connection_list.is_empty(),
        "bad connections at {:?}",
        c.sim.bad_connection_list
    );
}

/// Which LEDs are lit right now, as a bitmask over [`LED_ANODES`].
fn lit_mask(c: &Circuit) -> u8 {
    let mut mask = 0u8;
    for (i, (x, y)) in LED_ANODES.iter().enumerate() {
        if c.v(*x, *y) > LIT_V {
            mask |= 1 << i;
        }
    }
    mask
}

/// The one lit LED, or `None` when the board shows something else.
fn one_lit(c: &Circuit) -> Option<usize> {
    let mask = lit_mask(c);
    (mask.count_ones() == 1).then(|| mask.trailing_zeros() as usize)
}

#[test]
fn the_led_chase_example_advances_one_led_at_a_time() {
    // `loop()` lights one LED, prints its index, waits `delay(150)` and turns
    // it off. At 8_000 cycles a timestep that is 2_400_000 / 8_000 = 300
    // timesteps per LED, and the chip never drives two at once.
    let mut c = Circuit::new(LED_CHASE);
    assert_wiring_is_clean(&c);
    c.run(60); // setup(): Serial.begin, six pinMode calls, the greeting
    c.assert_clean();
    assert!(one_lit(&c).is_some(), "the first LED should already be lit");

    // Collect the runs of "this LED is the lit one" over a bit more than one
    // full turn of the ring.
    let mut runs: Vec<(Option<usize>, u32)> = Vec::new();
    let mut prev = one_lit(&c);
    let mut len = 1u32;
    let mut ambiguous = 0;
    for _ in 0..1900 {
        c.run(1);
        let now = one_lit(&c);
        if now.is_none() {
            ambiguous += 1;
        }
        if now == prev {
            len += 1;
        } else {
            runs.push((prev, len));
            prev = now;
            len = 1;
        }
    }
    runs.push((prev, len));
    c.assert_clean();

    assert_eq!(ambiguous, 0, "some step had no single LED lit");
    let lit: Vec<(usize, u32)> = runs
        .iter()
        .filter_map(|(i, n)| i.map(|i| (i, *n)))
        .collect();
    assert!(
        lit.len() >= 7,
        "expected at least 7 runs, saw {}",
        lit.len()
    );
    // The first run is the tail of one already in progress, and the last is
    // cut off by the sampling window; in between the ring must step in order,
    // wrapping at the sixth LED, and every run must be the 300 timesteps
    // delay(150) is worth at 8_000 cycles each.
    for (k, (index, steps)) in lit.iter().enumerate().skip(1) {
        assert_eq!(*index, (lit[0].0 + k) % 6, "run {k} of the chase");
        if k + 1 < lit.len() {
            assert!(
                (297..=303).contains(steps),
                "LED {index} was lit for {steps} timesteps, expected the 300 of delay(150)"
            );
        }
    }
}

#[test]
fn the_button_example_follows_the_switch() {
    let mut c = Circuit::new(BUTTON_LED);
    assert_wiring_is_clean(&c);
    let uno = c.elm(ElmKind::ArduinoUno);
    c.run(60);
    c.assert_clean();
    assert_eq!(lit_mask(&c), 0, "nothing is lit while the button is up");
    let greeting = String::from_utf8(c.sim.elms[uno].take_serial().unwrap()).unwrap();
    assert!(greeting.contains("press the button"), "{greeting:?}");

    // Clicking the switch in the circuit is `toggle_switch`, which also marks
    // the circuit for re-analysis: an open switch stamps nothing, a closed one
    // stamps a 0 V source, so the matrix itself changes. `analyze_circuit`
    // here is what a host does between frames (the wasm `Session::run` calls
    // it through `advance_analysis` whenever that flag is up).
    let switch = c.elms(ElmKind::Switch)[0];
    assert!(Editor::toggle_switch(&mut c.sim, switch));
    c.sim.analyze_circuit();
    c.run(40);
    c.assert_clean();
    assert_eq!(
        lit_mask(&c),
        0b11_1111,
        "all six LEDs follow the button down",
    );
    let down = String::from_utf8(c.sim.elms[uno].take_serial().unwrap()).unwrap();
    assert_eq!(down, "down\r\n");

    assert!(Editor::toggle_switch(&mut c.sim, switch));
    c.sim.analyze_circuit();
    c.run(40);
    c.assert_clean();
    assert_eq!(lit_mask(&c), 0, "and go out when it comes back up");
    let up = String::from_utf8(c.sim.elms[uno].take_serial().unwrap()).unwrap();
    assert_eq!(up, "up\r\n");
}

#[test]
fn the_serial_echo_example_answers_the_console() {
    let mut c = Circuit::new(SERIAL_ECHO);
    assert_wiring_is_clean(&c);
    let uno = c.elm(ElmKind::ArduinoUno);
    // Fifty-three characters of greeting at 9600 baud is 53 * 16_640 cycles,
    // about 110 timesteps of firmware — and the console only sees a byte once
    // its frame has finished.
    c.run(200);
    c.assert_clean();
    let greeting = String::from_utf8(c.sim.elms[uno].take_serial().unwrap()).unwrap();
    assert_eq!(
        greeting,
        "Hello from the circuit!\r\nType a line and press Enter.\r\n"
    );

    // What the console's input box sends: the line plus a newline. The sketch
    // echoes the characters and answers the newline.
    c.sim.elms[uno].serial_input(b"hi\n");
    c.run(200);
    c.assert_clean();
    let echo = String::from_utf8(c.sim.elms[uno].take_serial().unwrap()).unwrap();
    assert_eq!(echo, "hi  <- your line came back\r\n");
}

/// What the LCD example's panel shows, as its two 16-character lines.
fn lcd_lines(c: &Circuit, lcd: usize) -> Vec<String> {
    let mut info = vec![String::new(); 8];
    c.sim.elms[lcd].get_info(&mut info);
    // The element's info rows 3 and 4 are the two lines, bracketed.
    info[3..5]
        .iter()
        .map(|l| l.trim_matches(|ch| ch == '[' || ch == ']').to_string())
        .collect()
}

#[test]
fn the_lcd_example_greets_and_counts_its_uptime() {
    // This example runs on its own board (`board-lcd.txt`): the Uno's A4/A5
    // wired to an LCD 1602 I2C module on its own 5 V rail. Its Uno line asks
    // for 65_536 cycles per timestep rather than the other boards' 8_000,
    // because `lcd.init()` waits 1.05 s for the panel to power up — at 8_000
    // that is 2100 timesteps of a dark screen before the first character,
    // several seconds in a browser.
    let mut c = Circuit::new(LCD_HELLO);
    assert_wiring_is_clean(&c);
    let lcd = c.elm(ElmKind::Lcd1602I2c);

    // One firmware second is 16_000_000 / 65_536 = 244.1 timesteps. The
    // power-up wait ends at step 256.4, setup() writes the greeting within a
    // dozen steps, and the first pass of loop() prints `millis() / 1000`, which
    // is 1 by then. Stepped once: display on at 261, "uptime 1 s" complete at
    // 272.
    c.run(300);
    c.assert_clean();
    assert_eq!(
        lcd_lines(&c, lcd),
        vec!["Hello, Arduino! ", "uptime 1 s      "]
    );

    // loop() redraws every delay(200) plus the ~15 ms the redraw itself takes,
    // so the first pass to start after 2.0 s (step 488) lands a few passes
    // later: stepped once, "2 s" appeared at step 536 and "3 s" not until 748.
    // Step 560 sits well inside the "2 s" stretch.
    c.run(560 - 300);
    c.assert_clean();
    assert_eq!(
        lcd_lines(&c, lcd),
        vec!["Hello, Arduino! ", "uptime 2 s      "]
    );
}

/// Everything the Uno has printed since the last call.
fn serial_out(c: &mut Circuit, uno: usize) -> String {
    String::from_utf8(c.sim.elms[uno].take_serial().unwrap()).unwrap()
}

#[test]
fn the_serial_lcd_example_shows_what_is_typed_and_the_button_clears_it() {
    // `board-serial-lcd.txt`: the LCD example's board (the module on A4/A5,
    // its own 5 V rail, 65_536 cycles a timestep for `lcd.init()`'s one-second
    // wait) plus a push button from A0 to ground. One firmware second is 244.1
    // timesteps.
    let mut c = Circuit::new(SERIAL_LCD);
    assert_wiring_is_clean(&c);
    let uno = c.elm(ElmKind::ArduinoUno);
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    let blank = "                ";

    // setup() greets the console first, then waits out the panel's power-up
    // and puts a prompt on the glass. Stepped once: the first letter at step
    // 263, the prompt complete at 274.
    c.run(320);
    c.assert_clean();
    assert!(serial_out(&mut c, uno).contains("button clears"));
    assert_eq!(
        lcd_lines(&c, lcd),
        vec!["Type in Serial  ", "Button = clear  "]
    );

    // What the console sends for a line: the text and a newline. The first
    // character takes the prompt away; Enter moves to the second line.
    // Stepped once, sent at 320: blank at 321, "hello" complete at 324.
    c.sim.elms[uno].serial_input(b"hello\n");
    c.run(40);
    c.assert_clean();
    assert_eq!(lcd_lines(&c, lcd), vec!["hello           ", blank]);

    // Longer than the panel: sixteen characters fill the second line, the
    // seventeenth scrolls it up, and so again at the thirty-third. A scroll
    // rewrites both lines, about six timesteps. Stepped once, sent at 360:
    // the second scroll done at 397, "6789" complete at 399.
    c.sim.elms[uno].serial_input(b"abcdefghijklmnopqrstuvwxyz0123456789");
    c.run(100);
    c.assert_clean();
    assert_eq!(
        lcd_lines(&c, lcd),
        vec!["qrstuvwxyz012345", "6789            "]
    );

    // Pressing the push button clears the panel and says so on the console.
    // The press is held for 40 ms of firmware time, about as long as a click;
    // stepped once, the panel was blank one timestep after the press.
    let switch = c.elms(ElmKind::Switch)[0];
    let mut ed = Editor::new();
    assert!(ed.press_switch(&mut c.sim, switch));
    c.sim.analyze_circuit();
    c.run(10);
    assert!(ed.release_switch(&mut c.sim), "the button springs back");
    c.sim.analyze_circuit();
    c.run(30);
    c.assert_clean();
    assert_eq!(lcd_lines(&c, lcd), vec![blank, blank]);
    assert_eq!(serial_out(&mut c, uno), "cleared\r\n");

    // And typing starts again from the top-left corner.
    c.sim.elms[uno].serial_input(b"ok\n");
    c.run(40);
    c.assert_clean();
    assert_eq!(lcd_lines(&c, lcd), vec!["ok              ", blank]);

    // A browser can deliver mouse-down and mouse-up only a frame apart. The
    // sketch takes a change as soon as it sees one (the debounce only ignores
    // what follows), so a press one timestep long (4 ms) still clears.
    assert!(ed.press_switch(&mut c.sim, switch));
    c.sim.analyze_circuit();
    c.run(1);
    assert!(ed.release_switch(&mut c.sim));
    c.sim.analyze_circuit();
    c.run(30);
    c.assert_clean();
    assert_eq!(lcd_lines(&c, lcd), vec![blank, blank]);
    assert_eq!(serial_out(&mut c, uno), "cleared\r\n");
}

/// The strip's colour line, "LED 0-7: RRGGBB …".
fn strip_colours(c: &Circuit) -> Vec<String> {
    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Ws2812Strip)].get_info(&mut info);
    info[3]
        .trim_start_matches("LED 0-7: ")
        .split(' ')
        .map(str::to_string)
        .collect()
}

#[test]
fn the_rainbow_example_turns_the_colours_round_the_strip() {
    // 32 000 cycles (2 ms) a step: a frame every 10 steps.
    let mut c = Circuit::from_text(NEOPIXEL_RAINBOW);
    assert_wiring_is_clean(&c);
    c.run(30);
    c.assert_clean();
    let first = strip_colours(&c);
    assert_eq!(first.len(), 8);
    assert!(first.iter().all(|p| p != "-" && p != "000000"), "{first:?}");
    let distinct: std::collections::BTreeSet<&String> = first.iter().collect();
    assert!(
        distinct.len() >= 6,
        "the LEDs are spread round the wheel: {first:?}"
    );
    c.run(100);
    assert_ne!(strip_colours(&c), first, "and they move on");
}

/// Where to press key (row, column) of the example's keypad, anchored at
/// (-240, 48): keys start 40 right of it and 4 above it, 28 apart.
fn keypad_key(r: i32, col: i32) -> (i32, i32) {
    (-240 + 40 + 28 * col + 12, 48 - 4 + 28 * r + 12)
}

#[test]
fn the_keypad_example_prints_each_key_clicked() {
    let mut c = Circuit::from_text(KEYPAD_SERIAL);
    assert_wiring_is_clean(&c);
    let uno = c.elm(ElmKind::ArduinoUno);
    c.run(100);
    assert_eq!(serial_out(&mut c, uno), "Click a key on the keypad.\r\n");
    let mut ed = Editor::new();
    for (r, col, legend) in [(0, 2, '3'), (2, 1, '8'), (3, 2, '#')] {
        let (x, y) = keypad_key(r, col);
        assert!(ed.press_part(&mut c.sim, x, y));
        c.run(60);
        assert!(ed.release_part(&mut c.sim));
        c.run(60);
        assert_eq!(serial_out(&mut c, uno), format!("Key: {legend}\r\n"));
    }
    c.assert_clean();
}

/// The knob of the example's encoder, anchored at (-200, 48).
const EXAMPLE_KNOB: (i32, i32) = (-200 + 72, 48 - 8 + 40);

#[test]
fn the_encoder_example_counts_clicks_and_a_push_resets_it() {
    let mut c = Circuit::from_text(ENCODER_SERIAL);
    assert_wiring_is_clean(&c);
    let uno = c.elm(ElmKind::ArduinoUno);
    c.run(100);
    assert_eq!(serial_out(&mut c, uno), "Turn or push the knob.\r\n");
    let mut ed = Editor::new();
    let mut click = |c: &mut Circuit, p: (i32, i32)| {
        assert!(ed.press_part(&mut c.sim, p.0, p.1));
        c.run(40);
        ed.release_part(&mut c.sim);
        c.run(40);
    };
    let right = (EXAMPLE_KNOB.0 + 15, EXAMPLE_KNOB.1);
    let left = (EXAMPLE_KNOB.0 - 15, EXAMPLE_KNOB.1);
    click(&mut c, right);
    click(&mut c, right);
    click(&mut c, left);
    click(&mut c, EXAMPLE_KNOB);
    click(&mut c, left);
    c.assert_clean();
    assert_eq!(
        serial_out(&mut c, uno),
        "Position: 1\r\nPosition: 2\r\nPosition: 1\r\nReset to 0\r\nPosition: -1\r\n"
    );
}

/// The LEDs lit on the receiving board, one sample every 50 steps (25 ms),
/// with repeats folded: the digits it has been sent, in order.
fn digits_shown(c: &mut Circuit, steps: u32) -> Vec<Option<usize>> {
    let mut seen: Vec<Option<usize>> = Vec::new();
    for _ in 0..steps / 50 {
        c.run(50);
        let now = one_lit(c);
        if seen.last() != Some(&now) {
            seen.push(now);
        }
    }
    seen
}

#[test]
fn the_serial_link_example_lights_the_digit_the_other_board_sent() {
    let mut c = Circuit::from_text(SERIAL_LINK);
    assert_wiring_is_clean(&c);
    let unos = c.elms(ElmKind::ArduinoUno);
    // 8000 cycles a step is half a millisecond: a digit every 500 steps, the
    // first one lit within the first sample. Two boards in a debug build
    // are slow, so three digits have to do.
    let seen = digits_shown(&mut c, 1100);
    c.assert_clean();
    assert_eq!(seen, [Some(0), Some(1), Some(2)]);
    assert_eq!(serial_out(&mut c, unos[0]), "012");
    assert_eq!(serial_out(&mut c, unos[1]), "LED 0\r\nLED 1\r\nLED 2\r\n");
}

#[test]
fn the_serial_link_example_shows_nothing_without_the_link() {
    // Without the receiver's LINK label its D0 is on no one's line.
    let text = SERIAL_LINK.replace("207 160 16 144 16 0 LINK\n", "");
    assert_ne!(text, SERIAL_LINK);
    let mut c = Circuit::from_text(&text);
    assert_eq!(digits_shown(&mut c, 800), [None]);
}

/// The middle of the joystick in the joystick-motor example; a full
/// deflection is 28 pixels away.
const MOTOR_STICK: (i32, i32) = (464 + 72, 32);

fn bridge_a(c: &Circuit) -> String {
    let mut info = vec![String::new(); 8];
    c.sim.elms[c.elm(ElmKind::L298n)].get_info(&mut info);
    info[1].clone()
}

#[test]
fn the_joystick_motor_example_drives_the_motor_both_ways() {
    let mut c = Circuit::from_text(JOYSTICK_MOTOR);
    assert_wiring_is_clean(&c);
    let uno = c.elm(ElmKind::ArduinoUno);
    let motor = c.elm(ElmKind::DcMotor);
    c.run(100);
    assert_eq!(bridge_a(&c), "A: off", "the stick at rest");
    let mut ed = Editor::new();
    // All the way up: full speed forward.
    assert!(ed.press_part(&mut c.sim, MOTOR_STICK.0, MOTOR_STICK.1 - 28));
    c.run(200);
    assert_eq!(bridge_a(&c), "A: forward 100%");
    assert!(
        c.current(motor) > 0.5,
        "turning forward: {}",
        c.current(motor)
    );
    // Half way down: VRy 1.25 V reads 256, 256 below the middle, which
    // the sketch maps to 149 of 255 in reverse.
    ed.release_part(&mut c.sim);
    assert!(ed.press_part(&mut c.sim, MOTOR_STICK.0, MOTOR_STICK.1 + 14));
    c.run(200);
    assert_eq!(bridge_a(&c), "A: reverse 58%");
    assert!(
        c.current(motor) < -0.2,
        "turning back: {}",
        c.current(motor)
    );
    ed.release_part(&mut c.sim);
    c.run(200);
    assert_eq!(bridge_a(&c), "A: off", "let go: it stops driving");
    c.assert_clean();
    assert_eq!(
        serial_out(&mut c, uno),
        "speed 255\r\nspeed -149\r\nspeed 0\r\n"
    );
}

fn elm_info(c: &Circuit, kind: ElmKind) -> Vec<String> {
    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(kind)].get_info(&mut info);
    info
}

fn run_until_serial(c: &mut Circuit, needle: &str, max_steps: u32) -> String {
    let uno = c.elm(ElmKind::ArduinoUno);
    let mut out = String::new();
    for _ in 0..max_steps {
        c.run(1);
        out.push_str(&serial_out(c, uno));
        if out.contains(needle) {
            c.run(3);
            out.push_str(&serial_out(c, uno));
            break;
        }
    }
    out
}

#[test]
fn the_max7219_clock_example_counts_on_eight_digits() {
    let mut c = Circuit::new(MAX7219_CLOCK);
    assert_wiring_is_clean(&c);
    let out = run_until_serial(&mut c, "ready", 200);
    assert!(out.contains("MAX7219 8-digit counter ready"), "{out:?}");
    assert_eq!(elm_info(&c, ElmKind::Max7219Seg8)[1], "[      0.0]");
    // 32000 cycles/step = 2 ms/step -> 100 ms = 50 steps; run 70 steps to advance past 0.1.
    c.run(70);
    c.assert_clean();
    assert_eq!(elm_info(&c, ElmKind::Max7219Seg8)[1], "[      0.1]");
}

#[test]
fn the_sh1107_oled_example_draws_border_and_bar() {
    let mut c = Circuit::new(SH1107_OLED);
    assert_wiring_is_clean(&c);
    let out = run_until_serial(&mut c, "ready", 2000);
    assert!(out.contains("SH1107 128x128 OLED ready"), "{out:?}");
    c.assert_clean();
    let mem = c.sim.elms[c.elm(ElmKind::Sh1107)]
        .display_memory()
        .expect("SH1107 display memory");
    let shown = &mem[2048..];
    assert_eq!(shown[0], 1, "top-left corner lit");
    assert_eq!(shown[127 * 128 + 127], 1, "bottom-right corner lit");
    assert!(shown.iter().filter(|&&p| p != 0).count() > 500);
}

#[test]
fn the_ssd1306_oled_example_draws_graphics() {
    let mut c = Circuit::new(OLED_SSD1306);
    assert_wiring_is_clean(&c);
    let out = run_until_serial(&mut c, "ready", 2500);
    assert!(out.contains("SSD1306 OLED ready"), "{out:?}");
    c.assert_clean();
    let mem = c.sim.elms[c.elm(ElmKind::Ssd1306)]
        .display_memory()
        .expect("SSD1306 display memory");
    let shown = &mem[1024..];
    assert!(shown.iter().filter(|&&p| p != 0).count() > 300);
}

#[test]
fn the_tm1637_timer_example_shows_clock_with_colon() {
    let mut c = Circuit::new(TM1637_TIMER);
    assert_wiring_is_clean(&c);
    let out = run_until_serial(&mut c, "ready", 500);
    assert!(out.contains("TM1637 timer ready"), "{out:?}");
    c.assert_clean();
    assert_eq!(elm_info(&c, ElmKind::Tm1637)[1], "[00:00]");
}

#[test]
fn the_servo_sweep_example_tracks_the_potentiometer() {
    let mut c = Circuit::new(SERVO_SWEEP);
    assert_wiring_is_clean(&c);
    let out = run_until_serial(&mut c, "deg", 200);
    // Midpoint pot (0.5) reads ADC 511 -> map(511, 0, 1023, 0, 180) == 89.
    assert!(out.contains("Servo angle = 89 deg"), "{out:?}");
    c.run(80);
    c.assert_clean();
    let info = elm_info(&c, ElmKind::Servo);
    assert!(
        info[1].contains("89") || info[1].contains("90"),
        "servo at midpoint: {info:?}"
    );
}

#[test]
fn the_dht22_lcd_example_displays_temperature_and_humidity() {
    let mut c = Circuit::new(DHT22_LCD);
    assert_wiring_is_clean(&c);
    let out = run_until_serial(&mut c, "T=24.5C", 2000);
    assert!(out.contains("T=24.5C H=55.0%"), "{out:?}");
    c.assert_clean();
    let info = elm_info(&c, ElmKind::Lcd1602I2c);
    assert!(info.iter().any(|l| l.contains("Temp: 24.5 C")), "{info:?}");
    assert!(info.iter().any(|l| l.contains("Hum : 55.0 %")), "{info:?}");
}

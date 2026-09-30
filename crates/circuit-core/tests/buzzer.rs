// SPDX-License-Identifier: GPL-2.0-or-later
//! The buzzer on a board's pin: the pitch `tone()` plays, measured from the
//! board's pin trace, and an active buzzer switched by a level.

mod harness;

use circuit_core::avr;
use circuit_core::elm::ElmKind;
use harness::*;

/// `buzzer_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7): `tone(8, 440)`, `tone(8, 1000)`,
/// `noTone(8)`, then D8 high and low, 300 ms each, a line printed as each
/// begins.
const BUZZER_HEX: &str = include_str!("fixtures/buzzer_uno.hex");

/// A board and a buzzer at (-120, 144) — + joined to D8 (0, 144) by a
/// labelled net, − below it to ground. `active` picks the type.
fn board_and_buzzer(cycles_per_step: u32, active: bool, board_first: bool) -> String {
    let img = avr::parse_hex(BUZZER_HEX).expect("the fixture parses");
    let mut parts = vec![
        format!(
            "217 0 0 176 240 0 {cycles_per_step} {} {}",
            img.start,
            avr::b64_encode(&img.bytes)
        ),
        format!("238 -120 144 -56 160 0 {}", u8::from(active)),
    ];
    if !board_first {
        parts.reverse();
    }
    parts.extend([
        "207 -120 144 -136 144 0 BUZ".to_string(),
        "207 0 144 -16 144 0 BUZ".to_string(),
        gnd((-120, 160)),
    ]);
    join(&parts)
}

/// Run until the board has printed the whole line `line`, then `after`
/// seconds of simulation more.
fn run_past_line(c: &mut Circuit, line: &str, after: f64) {
    let uno = c.elm(ElmKind::ArduinoUno);
    let mut text = String::new();
    for _ in 0..20_000 {
        c.run(1);
        let out = c.sim.elms[uno].take_serial().expect("a console");
        text.push_str(&String::from_utf8(out).unwrap());
        if text.lines().any(|l| l == line) && text.ends_with('\n') {
            break;
        }
    }
    assert!(text.contains(line), "{text:?}");
    let until = c.sim.st.t + after;
    while c.sim.st.t < until {
        c.run(1);
    }
}

fn status(c: &Circuit) -> String {
    let mut arr = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Buzzer)].get_info(&mut arr);
    arr[1].clone()
}

#[test]
fn a_passive_buzzer_shows_the_pitch_tone_plays() {
    // tone() on Timer2 picks the smallest prescaler that fits OCR2A in a
    // byte, from the integer F_CPU / f / 2:
    //   440 Hz: 18 181 / 128 = 142, OCR2A 141, toggling every 128 * 142
    //           cycles: 16 MHz / (2 * 18 176) = 440.14 Hz;
    //   1000 Hz: 8000 / 32 = 250, OCR2A 249: 16 MHz / (2 * 8000) = 1000 Hz.
    // At 65536 cycles a step (4.096 ms) a step holds about two periods of
    // 440 Hz; at 8000 (0.5 ms) a period spans four or five steps.
    for (cycles_per_step, board_first, step_s) in [
        (65536, true, 4.096e-3),
        (65536, false, 4.096e-3),
        (8000, true, 0.5e-3),
    ] {
        let what = format!("{cycles_per_step} cycles a step, board first: {board_first}");
        // The simulation's time runs one timestep per step: 5 µs here.
        let steps_for = |firmware_s: f64| firmware_s / step_s * 5e-6;
        let mut c = Circuit::new(&board_and_buzzer(cycles_per_step, false, board_first));
        run_past_line(&mut c, "440", steps_for(0.1));
        c.assert_clean();
        assert_eq!(status(&c), "440.1 Hz", "{what}");
        run_past_line(&mut c, "1000", steps_for(0.1));
        assert_eq!(status(&c), "1000.0 Hz", "{what}");
        run_past_line(&mut c, "off", steps_for(0.1));
        assert_eq!(status(&c), "silent", "{what}");
        // A passive buzzer on a steady level makes no sound.
        run_past_line(&mut c, "high", steps_for(0.1));
        assert_eq!(status(&c), "silent", "{what}");
    }
}

#[test]
fn an_active_buzzer_sounds_while_its_pin_is_high() {
    let mut c = Circuit::new(&board_and_buzzer(65536, true, true));
    let steps = |firmware_s: f64| firmware_s / 4.096e-3 * 5e-6;
    run_past_line(&mut c, "off", steps(0.1));
    assert_eq!(status(&c), "silent");
    run_past_line(&mut c, "high", steps(0.1));
    assert_eq!(status(&c), "sounding");
    run_past_line(&mut c, "low", steps(0.1));
    assert_eq!(status(&c), "silent");
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! Sensors a sketch waits on, wired into circuits.
//!
//! These answer the firmware inside a timestep ([`circuit_core::pin_device`]):
//! the HC-SR04's echo starts a few hundred microseconds after the trigger and
//! `pulseIn` times it to the microsecond, which no step-end voltage can carry.
//! Driven by anything other than a board they read their pins as voltages.

mod harness;

use circuit_core::avr;
use circuit_core::elm::ElmKind;
use harness::*;

fn info(c: &Circuit, kind: ElmKind) -> Vec<String> {
    let mut arr = vec![String::new(); 10];
    c.sim.elms[c.elm(kind)].get_info(&mut arr);
    arr
}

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

/// Run until the board has printed `lines` whole lines, or `limit` steps.
fn serial_lines(c: &mut Circuit, lines: usize, limit: u32) -> Vec<String> {
    let uno = c.elm(ElmKind::ArduinoUno);
    let mut text = String::new();
    for _ in 0..limit {
        c.run(1);
        let out = c.sim.elms[uno]
            .take_serial()
            .expect("the Uno has a console");
        text.push_str(&String::from_utf8(out).unwrap());
        if text.matches("\r\n").count() >= lines {
            break;
        }
    }
    text.lines().map(str::to_string).collect()
}

// ---------------------------------------------------------------------------
// HC-SR04
// ---------------------------------------------------------------------------

/// `hcsr04_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7): a 10 µs trigger on D3, `pulseIn` on
/// D2, the echo width and centimetres printed every 100 ms.
const HCSR04_HEX: &str = include_str!("fixtures/hcsr04_uno.hex");

/// A board and an HC-SR04 at (-200, 32) — VCC, TRIG, ECHO, GND down its left
/// edge — set to `cm`, on labelled nets, with a 5 V rail and ground.
fn board_and_sonar(cycles_per_step: u32, cm: f64, sonar_first: bool) -> String {
    let mut parts = vec![
        uno(HCSR04_HEX, cycles_per_step),
        format!("228 -200 32 -56 80 0 {cm}"),
    ];
    if sonar_first {
        parts.reverse();
    }
    parts.extend([
        net((0, 48), "ECHO"),
        net((0, 64), "TRIG"),
        net((-200, 48), "TRIG"),
        net((-200, 64), "ECHO"),
        "R -200 32 -248 32 0 0 40 5 0 0 0.5".to_string(),
        gnd((-200, 80)),
    ]);
    join(&parts)
}

/// The sketch's lines as (echo µs, cm).
fn readings(lines: &[String]) -> Vec<(u32, u32)> {
    lines
        .iter()
        .map(|l| {
            let mut f = l.split(' ');
            let us = f.next().unwrap().parse().unwrap();
            let cm = f.next().unwrap().parse().unwrap();
            (us, cm)
        })
        .collect()
}

#[test]
fn pulsein_times_the_echo_inside_one_timestep_whatever_the_step() {
    // 100 cm is a 5.8 ms echo. Stepped once, every order and step size read
    // 5769 or 5770 µs: pulseIn converts its loop count to microseconds with
    // a fixed factor, which comes out about half a percent short, as it does
    // on the bench. At 65536 cycles a step the whole trigger-and-echo is one
    // step; at 8000 it spans a dozen.
    for (cycles_per_step, sonar_first) in [(65536, false), (65536, true), (8000, false)] {
        let what = format!("{cycles_per_step} cycles a step, sonar first: {sonar_first}");
        let mut c = Circuit::new(&board_and_sonar(cycles_per_step, 100.0, sonar_first));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{what}: {:?}",
            c.sim.bad_connection_list
        );
        let lines = serial_lines(&mut c, 3, 3000);
        c.assert_clean();
        let got = readings(&lines);
        assert_eq!(got.len(), 3, "{what}: {lines:?}");
        for (us, cm) in got {
            assert!((5760..=5780).contains(&us), "{what}: {us} µs");
            assert_eq!(cm, 99, "{what}");
        }
        assert_eq!(info(&c, ElmKind::Hcsr04)[2], "echo = 5.80 ms", "{what}");
    }
}

#[test]
fn moving_the_target_changes_the_next_reading() {
    let mut c = Circuit::new(&board_and_sonar(65536, 100.0, false));
    serial_lines(&mut c, 2, 3000);
    let i = c.elm(ElmKind::Hcsr04);
    let mut ei = c.sim.elms[i].edit_info(0).expect("a distance row");
    ei.value = 25.0;
    c.sim.elms[i].set_edit_value(0, &ei, &mut c.sim.st);
    // The line under way may still be the old distance. 25 cm is 1.45 ms;
    // stepped once, the readings after it were 1438 and 1444 µs.
    let lines = serial_lines(&mut c, 3, 3000);
    for (us, cm) in readings(&lines[1..]) {
        assert!((1430..=1450).contains(&us), "{us} µs");
        assert_eq!(cm, 24);
    }
    assert!(c.dump().contains("228 -200 32 -56 80 0 25"), "{}", c.dump());
}

/// An HC-SR04 at (0, 0) set to `cm`: a 5 V rail on VCC, a logic input on
/// TRIG, a 10 kΩ load from ECHO to ground.
fn sonar_bench(cm: f64) -> String {
    join(&[
        format!("228 0 0 144 48 0 {cm}"),
        "R 0 0 -48 0 0 0 40 5 0 0 0.5".to_string(),
        "L 0 16 -48 16 0 0 false 5 0".to_string(),
        res((0, 32), (-48, 32), 10_000.0),
        gnd((-48, 32)),
        gnd((0, 48)),
    ])
}

#[test]
fn a_trigger_from_a_plain_logic_input_is_answered_on_the_simulation_clock() {
    // Voltages at 5 µs a step: a trigger three steps wide, then the echo
    // for 10 cm, 580 µs, after the 200 µs burst.
    let mut c = Circuit::new(&sonar_bench(10.0));
    c.run(5);
    let input = c.elm(ElmKind::LogicInput);
    circuit_core::editor::Editor::toggle_switch(&mut c.sim, input);
    c.sim.analyze_circuit();
    c.run(3);
    circuit_core::editor::Editor::toggle_switch(&mut c.sim, input);
    c.sim.analyze_circuit();
    let fell = c.sim.st.t;
    let mut rose_at = None;
    let mut fell_at = None;
    for _ in 0..400 {
        c.run(1);
        let high = c.v(0, 32) > 2.5;
        match (rose_at, high) {
            (None, true) => rose_at = Some(c.sim.st.t),
            (Some(_), false) if fell_at.is_none() => fell_at = Some(c.sim.st.t),
            _ => {}
        }
    }
    c.assert_clean();
    let rose = rose_at.expect("the echo rose");
    let width = fell_at.expect("and fell") - rose;
    assert!(
        (rose - fell - 200e-6).abs() <= 15e-6,
        "{} µs",
        (rose - fell) * 1e6
    );
    assert!((width - 580e-6).abs() <= 10e-6, "{} µs", width * 1e6);
}

#[test]
fn without_a_supply_there_is_no_echo() {
    let body = sonar_bench(10.0).replace("R 0 0 -48 0 0 0 40 5 0 0 0.5", "g 0 0 -48 0 0");
    let mut c = Circuit::new(&body);
    c.run(5);
    let input = c.elm(ElmKind::LogicInput);
    circuit_core::editor::Editor::toggle_switch(&mut c.sim, input);
    c.sim.analyze_circuit();
    c.run(3);
    circuit_core::editor::Editor::toggle_switch(&mut c.sim, input);
    c.sim.analyze_circuit();
    for _ in 0..300 {
        c.run(1);
        assert!(c.v(0, 32) < 0.1);
    }
    assert_eq!(info(&c, ElmKind::Hcsr04)[3], "unpowered");
}

// ---------------------------------------------------------------------------
// DHT22
// ---------------------------------------------------------------------------

/// `dht22_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7): the Adafruit DHT library's read on
/// D2, spelled out, printing "temperature humidity" every 250 ms.
const DHT22_HEX: &str = include_str!("fixtures/dht22_uno.hex");

/// A board and a DHT22 at (-200, 32) — VCC, SDA, NC, GND down its left edge
/// — at `celsius` and `rh`, SDA to D2 over a labelled net.
fn board_and_dht(cycles_per_step: u32, celsius: f64, rh: f64, dht_first: bool) -> String {
    board_running_and_dht(DHT22_HEX, cycles_per_step, celsius, rh, dht_first)
}

/// `board_and_dht` with the board running `hex`.
fn board_running_and_dht(
    hex: &str,
    cycles_per_step: u32,
    celsius: f64,
    rh: f64,
    dht_first: bool,
) -> String {
    let mut parts = vec![
        uno(hex, cycles_per_step),
        format!("230 -200 32 -104 80 0 {celsius} {rh}"),
    ];
    if dht_first {
        parts.reverse();
    }
    parts.extend([
        net((0, 48), "DATA"),
        net((-200, 48), "DATA"),
        "R -200 32 -248 32 0 0 40 5 0 0 0.5".to_string(),
        gnd((-200, 80)),
    ]);
    join(&parts)
}

#[test]
fn a_sketch_reads_the_dht22_bit_by_bit_whatever_the_step() {
    // The whole exchange — 1.1 ms start, the answer, forty bits timed by
    // counting digitalRead loops — is about 6 ms of firmware: inside one
    // 65536-cycle step, across a dozen at 8000. Every bit is decided by
    // whether its high lasted longer than its low, so every one of them has
    // to reach the sketch while it is counting.
    for (cycles_per_step, dht_first) in [(65536, false), (65536, true), (8000, false)] {
        let what = format!("{cycles_per_step} cycles a step, sensor first: {dht_first}");
        let mut c = Circuit::new(&board_and_dht(cycles_per_step, 24.0, 40.0, dht_first));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{what}: {:?}",
            c.sim.bad_connection_list
        );
        let lines = serial_lines(&mut c, 2, 3000);
        c.assert_clean();
        assert_eq!(lines, ["24.0 40.0", "24.0 40.0"], "{what}");
        assert_eq!(info(&c, ElmKind::Dht22)[3], "replies = 2", "{what}");
    }
}

/// `dht22_lib_uno.ino.txt`, compiled the same way with the Adafruit DHT
/// sensor library 1.4.7 itself, printing every 2.1 s.
const DHT22_LIB_HEX: &str = include_str!("fixtures/dht22_lib_uno.hex");

#[test]
fn the_adafruit_dht_library_itself_reads_the_sensor_on_the_uno() {
    // 2.1 s of loop is 33.6 M cycles: 513 steps of 65536. The library's
    // own expectPulse counts loop iterations against a timeout computed from
    // F_CPU, the way the spelled-out sketch does.
    for dht_first in [false, true] {
        let mut c = Circuit::new(&board_running_and_dht(
            DHT22_LIB_HEX,
            65536,
            -5.5,
            72.5,
            dht_first,
        ));
        let lines = serial_lines(&mut c, 2, 2000);
        c.assert_clean();
        assert_eq!(
            lines,
            ["-5.5 72.5", "-5.5 72.5"],
            "sensor first: {dht_first}"
        );
    }
}

#[test]
fn a_new_reading_on_the_sensor_is_what_the_next_read_gets() {
    let mut c = Circuit::new(&board_and_dht(65536, 24.0, 40.0, false));
    serial_lines(&mut c, 1, 3000);
    let i = c.elm(ElmKind::Dht22);
    let mut t = c.sim.elms[i].edit_info(0).expect("a temperature row");
    t.value = -12.3;
    c.sim.elms[i].set_edit_value(0, &t, &mut c.sim.st);
    let mut h = c.sim.elms[i].edit_info(1).expect("a humidity row");
    h.value = 65.5;
    c.sim.elms[i].set_edit_value(1, &h, &mut c.sim.st);
    let lines = serial_lines(&mut c, 1, 3000);
    assert_eq!(lines, ["-12.3 65.5"]);
}

#[test]
fn an_unpowered_dht22_leaves_the_read_failing() {
    let body = board_and_dht(65536, 24.0, 40.0, false)
        .replace("R -200 32 -248 32 0 0 40 5 0 0 0.5", "g -200 32 -248 32 0");
    let mut c = Circuit::new(&body);
    let lines = serial_lines(&mut c, 1, 3000);
    assert_eq!(lines, ["failed"]);
    assert_eq!(info(&c, ElmKind::Dht22)[3], "unpowered");
}

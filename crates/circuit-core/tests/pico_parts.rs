// SPDX-License-Identifier: GPL-2.0-or-later
//! Parts that answer firmware inside a timestep ([`circuit_core::pin_device`]),
//! on the Raspberry Pi Pico board: the same HC-SR04 the Uno and the
//! ESP32-C3 tests use, driven by an arduino-pico sketch.
//!
//! `fixtures/rp2040/hcsr04.bin` is `hcsr04.ino.txt` compiled by arduino-cli
//! 1.5.1 for `rp2040:rp2040:rpipico:usbstack=nousb` (arduino-pico 6.1.0).

mod harness;

use circuit_core::elm::pico::PicoElm;
use circuit_core::elm::{Elm, ElmKind};
use harness::*;

const HCSR04: &[u8] = include_bytes!("fixtures/rp2040/hcsr04.bin");

/// The board line anchored at (0, 0), running `file`, `ns` of firmware time
/// a timestep.
fn board(file: &[u8], ns: i64) -> String {
    let mut e = PicoElm::new(0, 0);
    e.ns_per_step = ns;
    e.load_firmware_bin(file).expect("the firmware boots");
    e.dump()
}

/// Left header posts: pin n is at (0, 16 × n).
const GP2: (i32, i32) = (0, 64);
const GP3: (i32, i32) = (0, 80);

fn net_left(p: (i32, i32), name: &str) -> String {
    format!("207 {} {} {} {} 0 {name}", p.0, p.1, p.0 - 16, p.1)
}

/// Run until the board has printed `lines` whole lines, or `limit` steps.
fn serial_lines(c: &mut Circuit, lines: usize, limit: u32) -> Vec<String> {
    let b = c.elm(ElmKind::RaspberryPiPico);
    let mut text = String::new();
    for _ in 0..limit {
        c.run(1);
        let out = c.sim.elms[b]
            .take_serial()
            .expect("the board has a console");
        text.push_str(&String::from_utf8(out).unwrap());
        if text.matches("\r\n").count() >= lines {
            break;
        }
    }
    text.lines().map(str::to_string).collect()
}

fn info(c: &Circuit, kind: ElmKind) -> Vec<String> {
    let mut arr = vec![String::new(); 10];
    c.sim.elms[c.elm(kind)].get_info(&mut arr);
    arr
}

/// The board and an HC-SR04 at (-200, 32) — VCC, TRIG, ECHO, GND down its
/// left edge — set to `cm`: TRIG from GP3, ECHO to GP2, on labelled nets.
fn board_and_sonar(ns: i64, cm: f64, sonar_first: bool) -> String {
    let mut parts = vec![board(HCSR04, ns), format!("228 -200 32 -56 80 0 {cm}")];
    if sonar_first {
        parts.reverse();
    }
    parts.extend([
        net_left(GP2, "ECHO"),
        net_left(GP3, "TRIG"),
        net_left((-200, 48), "TRIG"),
        net_left((-200, 64), "ECHO"),
        "R -200 32 -248 32 0 0 40 5 0 0 0.5".to_string(),
        gnd((-200, 80)),
    ]);
    join(&parts)
}

#[test]
fn pulsein_on_the_pico_times_the_echo_inside_one_timestep() {
    // 100 cm is a 5.8 ms echo. At 10 ms a step the trigger and the whole
    // echo are inside one step; at 0.5 ms they span a dozen. The sonar is
    // listed before or after the board.
    for (ns, sonar_first) in [(10_000_000, false), (10_000_000, true), (500_000, false)] {
        let what = format!("{ns} ns a step, sonar first: {sonar_first}");
        let mut c = Circuit::new(&board_and_sonar(ns, 100.0, sonar_first));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{what}: {:?}",
            c.sim.bad_connection_list
        );
        let lines = serial_lines(&mut c, 3, 5000);
        c.assert_clean();
        assert_eq!(lines.len(), 3, "{what}: {lines:?}");
        for l in &lines {
            let mut f = l.split(' ');
            let us: u32 = f.next().unwrap().parse().unwrap();
            let cm: u32 = f.next().unwrap().parse().unwrap();
            // pulseIn counts from the first micros() it sees the pin high,
            // so it comes out up to a microsecond or two short.
            assert!((5797..=5800).contains(&us), "{what}: {us} µs");
            assert_eq!(cm, us / 58, "{what}: {l}");
        }
        assert_eq!(info(&c, ElmKind::Hcsr04)[2], "echo = 5.80 ms", "{what}");
    }
}

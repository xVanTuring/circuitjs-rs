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

/// `rp2040/mpu6050.ino.txt`, same build: two MPU-6050 registers read over
/// Wire with a repeated start, printed on Serial1.
const MPU6050: &[u8] = include_bytes!("fixtures/rp2040/mpu6050.bin");

#[test]
fn a_register_device_answers_the_register_the_pico_points_at() {
    // Header posts 5 and 6 are GP4 (SDA) and GP5 (SCL). The module at
    // (-400, 64) has GND, VCC, SDA, SCL, AD0 down its left edge; AD0 low
    // makes it 0x68. The register pointer moves inside the run, so the two
    // reads name two different registers and get two different answers.
    for module_first in [false, true] {
        let mut parts = vec![
            board(MPU6050, 1_000_000),
            "247 -400 64 -264 128 0 0 0 1 0 0 0 25".to_string(),
        ];
        if module_first {
            parts.swap(0, 1);
        }
        parts.extend([
            gnd((-400, 64)),
            "R -400 80 -440 80 0 0 40 3.3 0 0 0.5".to_string(),
            net_left((-400, 96), "SDA"),
            net_left((-400, 112), "SCL"),
            gnd((-400, 128)),
            net_left((0, 96), "SDA"),
            net_left((0, 112), "SCL"),
        ]);
        let mut c = Circuit::with_options(
            "$ 1 0.001 10.20027730826997 50 5 50 0.00000000005",
            &join(&parts),
        );
        assert!(c.sim.bad_connection_list.is_empty());
        let lines = serial_lines(&mut c, 2, 200);
        c.assert_clean();
        assert_eq!(lines, ["who 68", "pwr 40"], "module first: {module_first}");
    }
}

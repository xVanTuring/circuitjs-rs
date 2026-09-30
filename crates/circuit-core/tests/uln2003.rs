// SPDX-License-Identifier: GPL-2.0-or-later
//! The 28BYJ-48 stepper on its ULN2003 board, from fixed levels and from the
//! Arduino Stepper library.
//!
//! `uln2003_uno.hex` is `uln2003_uno.ino.txt` next to it, compiled by
//! arduino-cli (`arduino:avr:uno` 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7,
//! Stepper 1.1.3).

mod harness;

use circuit_core::avr;
use circuit_core::elm::ElmKind;
use harness::*;

/// The board at (400, 0): IN1..IN4, +, - down its left edge.
fn board_at(x: i32) -> String {
    format!("256 {x} 0 {} 80 0", x + 192)
}

fn rail(p: (i32, i32), volts: f64) -> String {
    format!(
        "R {} {} {} {} 0 0 40 {volts} 0 0 0.5",
        p.0,
        p.1,
        p.0 - 40,
        p.1
    )
}

fn info(c: &Circuit) -> Vec<String> {
    let mut info = vec![String::new(); 8];
    c.sim.elms[c.elm(ElmKind::Uln2003Stepper)].get_info(&mut info);
    info
}

/// The board on `supply` volts with the inputs tied high as given.
fn fixed(supply: f64, on: [bool; 4]) -> String {
    let mut parts = vec![board_at(0), rail((0, 64), supply), gnd((0, 80))];
    for (k, &high) in on.iter().enumerate() {
        let p = (0, 16 * k as i32);
        parts.push(if high { rail(p, 5.0) } else { gnd(p) });
    }
    join(&parts)
}

#[test]
fn each_input_high_draws_one_phase_from_the_supply() {
    for (on, phases) in [
        ([false; 4], 0.0),
        ([true, false, false, false], 1.0),
        ([true, true, false, false], 2.0),
    ] {
        let mut c = Circuit::new(&fixed(5.0, on));
        c.run(3);
        c.assert_clean();
        let i = c.elm(ElmKind::Uln2003Stepper);
        // 50 Ω a phase across 5 V: 100 mA each, in at +.
        let into = c.sim.elms[i].get_current_into_node(4);
        assert_abs(-into, 0.1 * phases, 1e-6, "supply current");
        assert!(max_kcl_residual(&c) < 1e-9, "{:?}", kcl_residual(&c));
    }
    let c = {
        let mut c = Circuit::new(&fixed(5.0, [true, true, false, false]));
        c.run(3);
        c
    };
    assert_eq!(info(&c)[3], "phases on: A B");
}

#[test]
fn without_a_supply_it_does_not_turn() {
    let mut c = Circuit::new(&fixed(0.0, [true, true, false, false]));
    c.run(3);
    assert_eq!(info(&c)[3], "unpowered");
    assert_eq!(info(&c)[2], "position = 0 steps");
}

const ULN2003_HEX: &str = include_str!("fixtures/uln2003_uno.hex");

#[test]
fn the_stepper_library_turns_it_a_quarter_forward_and_a_half_back() {
    let img = avr::parse_hex(ULN2003_HEX).expect("the fixture parses");
    let uno = format!(
        "217 0 0 176 240 0 16000 {} {}",
        img.start,
        avr::b64_encode(&img.bytes)
    );
    let d = |n: i32| (0, 16 + 16 * n);
    let net =
        |p: (i32, i32), name: &str| format!("207 {} {} {} {} 0 {name}", p.0, p.1, p.0 - 16, p.1);
    for board_first in [false, true] {
        let mut parts = vec![
            uno.clone(),
            board_at(400),
            rail((400, 64), 5.0),
            gnd((400, 80)),
        ];
        if board_first {
            parts.swap(0, 1);
        }
        for k in 0..4 {
            let name = format!("IN{}", k + 1);
            parts.push(net((400, 16 * k), &name));
            parts.push(net(d(8 + k), &name));
        }
        let mut c = Circuit::with_options(
            "$ 1 0.001 10.20027730826997 50 5 50 0.00000000005",
            &join(&parts),
        );
        assert!(c.sim.bad_connection_list.is_empty());
        let uno_i = c.elm(ElmKind::ArduinoUno);
        let mut text = String::new();
        // 15 rpm is 1953 µs a step: 512 steps take a second, 1024 two.
        for _ in 0..3300 {
            c.run(1);
            let out = c.sim.elms[uno_i].take_serial().unwrap();
            text.push_str(&String::from_utf8(out).unwrap());
            if text == "forward\r\n" {
                // The library writes its pins one at a time, IN1, IN3, IN2,
                // IN4, so its very first step energises IN3 alone for a few
                // cycles and the rotor is pulled in there, half a step past
                // IN2 + IN3, where it settles: 511 full steps less that half.
                assert_eq!(info(&c)[2], "position = 510.5 steps", "{board_first}");
                assert_eq!(info(&c)[1], "angle = 89.7°");
                text.push('.');
            }
        }
        c.assert_clean();
        assert_eq!(text, "forward\r\n.back\r\n", "board first: {board_first}");
        assert_eq!(info(&c)[2], "position = -513.5 steps");
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! The 74HC595 serial-in, parallel-out shift register, wired into circuits.
//!
//! Two ways of being driven, and both have to work: by hand (logic inputs a
//! test toggles, read as voltages at the end of each timestep) and by a
//! sketch's `shiftOut`, whose clock pulses all happen inside one timestep and
//! only reach the chip through the board's pin traces. The daisy chain is the
//! case that needs the chip to trace its own serial output, and to line up
//! traces that arrive a step apart — so it runs with the parts in both orders.

mod harness;

use circuit_core::avr;
use circuit_core::editor::Editor;
use circuit_core::elm::ElmKind;
use harness::*;

/// A 74HC595 anchored at (0, 0): DS, SHCP, STCP, MR, OE, VCC, GND down the
/// left edge from (0, 0) on a 16 pitch; Q0..Q7 then Q7S down the right edge
/// from (96, 0).
const CHIP: &str = "222 0 0 96 128 0";

fn q(i: i32) -> (i32, i32) {
    (96, 16 * i)
}
const Q7S: (i32, i32) = (96, 128);

/// Logic inputs on DS (high), SHCP, STCP (low), MR (high, not resetting) and
/// OE (low, outputs on), a 5 V rail on VCC, ground on GND, and a 10 kΩ load
/// from every output to ground.
fn bench(chip: &str) -> String {
    let mut parts = vec![
        chip.to_string(),
        "L 0 0 -48 0 0 1 false 5 0".to_string(),
        "L 0 16 -48 16 0 0 false 5 0".to_string(),
        "L 0 32 -48 32 0 0 false 5 0".to_string(),
        "L 0 48 -48 48 0 1 false 5 0".to_string(),
        "L 0 64 -48 64 0 0 false 5 0".to_string(),
        "R 0 80 -48 80 0 0 40 5 0 0 0.5".to_string(),
        gnd((0, 96)),
    ];
    for i in 0..=8 {
        let y = 16 * i;
        parts.push(res((96, y), (144, y), 10_000.0));
        parts.push(gnd((144, y)));
    }
    join(&parts)
}

const DS: usize = 0;
const SHCP: usize = 1;
const STCP: usize = 2;
const MR: usize = 3;
const OE: usize = 4;

/// Flip logic input `which` (in the order `bench` lists them) and let the
/// circuit settle for two steps.
fn flip(c: &mut Circuit, which: usize) {
    let input = c.elms(ElmKind::LogicInput)[which];
    assert!(Editor::toggle_switch(&mut c.sim, input));
    c.sim.analyze_circuit();
    c.run(2);
}

fn pulse(c: &mut Circuit, which: usize) {
    flip(c, which);
    flip(c, which);
}

/// The outputs Q0..Q7 as a byte, reading above 2.5 V as a one.
fn outputs(c: &Circuit) -> u8 {
    (0..8).fold(0, |acc, i| acc | (u8::from(c.v(q(i).0, q(i).1) > 2.5) << i))
}

#[test]
fn clocked_by_hand_it_shifts_on_shcp_and_shows_on_stcp() {
    let mut c = Circuit::new(&bench(CHIP));
    assert!(
        c.sim.bad_connection_list.is_empty(),
        "{:?}",
        c.sim.bad_connection_list
    );
    c.run(5);
    c.assert_clean();
    assert_eq!(outputs(&c), 0);

    // Three shifts of a high DS fill the first three stages, but the outputs
    // show the storage register, which has not been loaded yet.
    for _ in 0..3 {
        pulse(&mut c, SHCP);
    }
    assert_eq!(outputs(&c), 0, "nothing latched yet");
    pulse(&mut c, STCP);
    assert_eq!(outputs(&c), 0b0000_0111);
    // A driven output against a 10 kΩ load sits close to the rail.
    assert!(c.v(q(0).0, q(0).1) > 4.9, "{}", c.v(q(0).0, q(0).1));

    // Five more shifts of a low DS push the ones up to stages 5..7. Q7S shows
    // stage 7 straight away — it is not behind the storage register.
    flip(&mut c, DS);
    for _ in 0..5 {
        pulse(&mut c, SHCP);
    }
    assert!(c.v(Q7S.0, Q7S.1) > 4.9, "Q7S follows the shift register");
    assert_eq!(outputs(&c), 0b0000_0111, "Q0..Q7 still show the old latch");

    // OE high lets go of Q0..Q7 (the loads pull them down) but not of Q7S.
    flip(&mut c, OE);
    assert_eq!(outputs(&c), 0);
    assert!(c.v(Q7S.0, Q7S.1) > 4.9);
    flip(&mut c, OE);
    assert_eq!(outputs(&c), 0b0000_0111);

    // MR low clears the shift register, not the storage register.
    flip(&mut c, MR);
    assert!(c.v(Q7S.0, Q7S.1) < 0.1);
    assert_eq!(outputs(&c), 0b0000_0111);
    flip(&mut c, MR);
    pulse(&mut c, STCP);
    assert_eq!(outputs(&c), 0);
    c.assert_clean();

    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Hc595)].get_info(&mut info);
    assert_eq!(info[0], "74HC595 shift register");
}

#[test]
fn with_both_clocks_on_one_wire_the_outputs_are_one_shift_behind() {
    // "If both clocks are connected together, the shift register will always
    // be one clock pulse ahead of the storage register" (datasheet).
    let tied = bench(CHIP).replace("L 0 32 -48 32 0 0 false 5 0", "w 0 16 0 32 0");
    let mut c = Circuit::new(&tied);
    c.run(5);
    for _ in 0..3 {
        pulse(&mut c, SHCP);
    }
    assert_eq!(outputs(&c), 0b0000_0011);
}

#[test]
fn without_a_supply_it_drives_nothing() {
    let unpowered = bench(CHIP).replace("R 0 80 -48 80 0 0 40 5 0 0 0.5", "g 0 80 -48 80 0");
    let mut c = Circuit::new(&unpowered);
    c.run(5);
    for _ in 0..3 {
        pulse(&mut c, SHCP);
    }
    pulse(&mut c, STCP);
    assert_eq!(outputs(&c), 0);
    c.assert_clean();
}

/// `shift595_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7): two `shiftOut`s into a chain of two
/// chips on D11 (data), D12 (clock) and D8 (latch), then the latch.
const SHIFT595_HEX: &str = include_str!("fixtures/shift595_uno.hex");

/// A board and two chips in a chain, connected by labelled nets: the board's
/// data into the first chip, the first chip's Q7S into the second's DS, clock
/// and latch to both. `order` lists the three element lines in the order the
/// file carries them.
fn chain(order: [usize; 3]) -> String {
    let img = avr::parse_hex(SHIFT595_HEX).expect("the fixture parses");
    let uno = format!(
        "217 0 0 176 240 0 8000 {} {}",
        img.start,
        avr::b64_encode(&img.bytes)
    );
    let first = "222 -400 0 -304 128 0".to_string();
    let second = "222 -400 200 -304 328 0".to_string();
    let lines = [uno, first, second];
    let mut parts: Vec<String> = order.iter().map(|&i| lines[i].clone()).collect();

    let net =
        |p: (i32, i32), name: &str| format!("207 {} {} {} {} 0 {name}", p.0, p.1, p.0 - 16, p.1);
    // The board: D8 latch, D11 data, D12 clock.
    parts.push(net((0, 144), "LATCH"));
    parts.push(net((0, 192), "DATA"));
    parts.push(net((0, 208), "CLOCK"));
    parts.push("R 400 0 440 0 0 0 40 5 0 0 0.5".to_string());
    parts.push("207 400 0 400 16 0 VCC".to_string());
    parts.push(gnd((400, 64)));
    parts.push("207 400 64 400 80 0 GND".to_string());
    for (top, ds) in [(0, "DATA"), (200, "CHAIN")] {
        parts.push(net((-400, top), ds));
        parts.push(net((-400, top + 16), "CLOCK"));
        parts.push(net((-400, top + 32), "LATCH"));
        parts.push(net((-400, top + 48), "VCC")); // MR held high
        parts.push(net((-400, top + 64), "GND")); // OE held low
        parts.push(net((-400, top + 80), "VCC"));
        parts.push(net((-400, top + 96), "GND"));
        for i in 0..8 {
            parts.push(res((-304, top + 16 * i), (-256, top + 16 * i), 10_000.0));
            parts.push(format!(
                "207 -256 {} -240 {} 0 GND",
                top + 16 * i,
                top + 16 * i
            ));
        }
    }
    // The first chip's serial output feeds the second.
    parts.push("207 -304 128 -288 128 0 CHAIN".to_string());
    join(&parts)
}

fn chip_byte(c: &Circuit, top: i32) -> u8 {
    (0..8).fold(0, |acc, i| {
        acc | (u8::from(c.v(-304, top + 16 * i) > 2.5) << i)
    })
}

#[test]
fn a_sketch_fills_a_chain_of_two_whatever_order_the_parts_are_in() {
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [2, 0, 1]] {
        let mut c = Circuit::new(&chain(order));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{order:?}: {:?}",
            c.sim.bad_connection_list
        );
        // setup() is a few thousand cycles: done within the first steps, and
        // a chip behind the board in the list catches up a step or two later.
        c.run(20);
        c.assert_clean();
        assert_eq!(
            chip_byte(&c, 0),
            0xA5,
            "{order:?}: the last byte stays in the first chip"
        );
        assert_eq!(
            chip_byte(&c, 200),
            0x3C,
            "{order:?}: the first byte went on to the second"
        );
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! The bipolar stepper motor and the A4988 driver, wired into circuits.
//!
//! The motor turns by the order its coils are energised in, half a step at a
//! time, so it can be driven by anything that sets four wires: logic inputs
//! a test flips, a board's pins, or the driver. The driver counts rising edges
//! on STEP, which a sketch pulses far faster than a timestep — so both parts
//! replay pin traces, and the driver traces its own outputs for the motor.

mod harness;

use circuit_core::editor::Editor;
use circuit_core::elm::ElmKind;
use harness::*;

/// The info rows of the first element of `kind`.
fn info(c: &Circuit, kind: ElmKind) -> Vec<String> {
    let mut arr = vec![String::new(); 10];
    c.sim.elms[c.elm(kind)].get_info(&mut arr);
    arr
}

/// The motor's position in full steps, from its "position = N steps" row.
fn position(c: &Circuit) -> f64 {
    let rows = info(c, ElmKind::StepperMotor);
    let row = &rows[2];
    row.trim_start_matches("position = ")
        .trim_end_matches(" steps")
        .parse()
        .unwrap_or_else(|_| panic!("no position in {rows:?}"))
}

fn angle(c: &Circuit) -> f64 {
    let rows = info(c, ElmKind::StepperMotor);
    let row = &rows[1];
    row.trim_start_matches("angle = ")
        .trim_end_matches('°')
        .parse()
        .unwrap_or_else(|_| panic!("no angle in {rows:?}"))
}

/// Set logic input `which` (in file order) to `high`, and let the circuit
/// settle for two steps.
fn set(c: &mut Circuit, which: usize, high: bool) {
    let input = c.elms(ElmKind::LogicInput)[which];
    let is_high = c.sim.elms[input].base().volts[0] > 2.5;
    if is_high != high {
        assert!(Editor::toggle_switch(&mut c.sim, input));
        c.sim.analyze_circuit();
    }
    c.run(2);
}

// ---------------------------------------------------------------------------
// The motor on its own
// ---------------------------------------------------------------------------

/// A motor anchored at (0, 0) — A- (0, 0), A+ (0, 16), B+ (0, 32), B- (0, 48)
/// — with a logic input on each wire, all low.
const COILS: &str = "226 0 0 128 48 0\n\
                     L 0 0 -48 0 0 0 false 5 0\n\
                     L 0 16 -48 16 0 0 false 5 0\n\
                     L 0 32 -48 32 0 0 false 5 0\n\
                     L 0 48 -48 48 0 0 false 5 0\n";
const A_MINUS: usize = 0;
const A_PLUS: usize = 1;
const B_PLUS: usize = 2;
const B_MINUS: usize = 3;

/// Put the four wires at `levels`, in the order A+, A-, B+, B-.
fn coils(c: &mut Circuit, levels: [bool; 4]) {
    for (input, high) in [A_PLUS, A_MINUS, B_PLUS, B_MINUS].into_iter().zip(levels) {
        set(c, input, high);
    }
}

#[test]
fn the_order_the_coils_are_energised_in_turns_the_rotor() {
    let mut c = Circuit::new(COILS);
    assert!(
        c.sim.bad_connection_list.is_empty(),
        "{:?}",
        c.sim.bad_connection_list
    );
    c.run(5);
    c.assert_clean();
    assert_eq!(position(&c), 0.0);
    assert_eq!(info(&c, ElmKind::StepperMotor)[3], "coils off");

    // The first field the rotor feels is where it is: it pulls in to that
    // position, which is where the count starts.
    coils(&mut c, [true, false, false, false]); // A+
    assert_eq!(position(&c), 0.0);
    // A+ and B+ together: half a step on, then B+ alone another half.
    coils(&mut c, [true, false, true, false]);
    assert_eq!(position(&c), 0.5);
    coils(&mut c, [false, false, true, false]);
    assert_eq!(position(&c), 1.0);
    assert_eq!(angle(&c), 1.8);
    coils(&mut c, [false, true, true, false]); // A- B+
    assert_eq!(position(&c), 1.5);
    // The same field backwards turns it back.
    coils(&mut c, [false, false, true, false]);
    assert_eq!(position(&c), 1.0);
    coils(&mut c, [false, true, true, false]);

    // Two-phase full steps: A- B+, A- B-, A+ B-, A+ B+.
    coils(&mut c, [false, true, false, true]);
    assert_eq!(position(&c), 2.5);
    coils(&mut c, [true, false, false, true]);
    assert_eq!(position(&c), 3.5);
    coils(&mut c, [true, false, true, false]);
    assert_eq!(position(&c), 4.5);

    // With both coils off the rotor stays put, and it is still there when
    // the same field comes back. (Coils are switched one wire at a time, so
    // B+ going low first leaves A+ alone: half a step back.)
    coils(&mut c, [true, false, false, false]);
    assert_eq!(position(&c), 4.0);
    coils(&mut c, [false, false, false, false]);
    assert_eq!(info(&c, ElmKind::StepperMotor)[3], "coils off");
    assert_eq!(position(&c), 4.0);
    coils(&mut c, [true, false, false, false]);
    assert_eq!(position(&c), 4.0);
    coils(&mut c, [true, false, true, false]);
    assert_eq!(position(&c), 4.5);
    c.assert_clean();

    // Round the clock: 200 steps a turn, and the angle wraps.
    for _ in 0..50 {
        for levels in [
            [false, true, true, false],
            [false, true, false, true],
            [true, false, false, true],
            [true, false, true, false],
        ] {
            coils(&mut c, levels);
        }
    }
    assert_eq!(position(&c), 204.5);
    assert!((angle(&c) - 8.1).abs() < 1e-9, "{}", angle(&c));
}

#[test]
fn a_coil_is_a_resistor_between_its_two_wires() {
    let mut c = Circuit::new(COILS);
    coils(&mut c, [true, false, false, false]);
    // 5 V across one coil of 30 Ω: the current leaves A+'s node into the
    // coil and comes back out into A-'s.
    let motor = c.elm(ElmKind::StepperMotor);
    let amps = 5.0 / 30.0;
    assert_abs(
        c.sim.elms[motor].get_current_into_node(1),
        -amps,
        1e-6,
        "A+",
    );
    assert_abs(c.sim.elms[motor].get_current_into_node(0), amps, 1e-6, "A-");
    assert_abs(c.sim.elms[motor].get_current_into_node(2), 0.0, 1e-9, "B+");
    c.assert_clean();
}

// ---------------------------------------------------------------------------
// The driver, clocked by hand
// ---------------------------------------------------------------------------

/// An A4988 anchored at (0, 0): ENABLE, MS1, MS2, MS3, RESET, SLEEP, STEP,
/// DIR down the left edge; VMOT, GND, 2B, 2A, 1A, 1B, VDD, GND down the
/// right edge at x = 112. The motor sits beside it with each wire straight
/// across from the output Wokwi's docs wire it to: 2B to A-, 2A to A+, 1A to
/// B+, 1B to B-. Logic inputs on ENABLE, MS1, MS2, MS3, STEP and DIR (all
/// low), RESET wired to SLEEP (which the board pulls up), 12 V on VMOT and
/// 5 V on VDD.
fn driver_bench() -> String {
    join(&[
        "227 0 0 112 112 0".to_string(),
        "L 0 0 -48 0 0 0 false 5 0".to_string(),
        "L 0 16 -48 16 0 0 false 5 0".to_string(),
        "L 0 32 -48 32 0 0 false 5 0".to_string(),
        "L 0 48 -48 48 0 0 false 5 0".to_string(),
        "L 0 96 -48 96 0 0 false 5 0".to_string(),
        "L 0 112 -48 112 0 0 false 5 0".to_string(),
        wire((0, 64), (0, 80)),
        "R 112 0 160 0 0 0 40 12 0 0 0.5".to_string(),
        gnd((112, 16)),
        "R 112 96 160 96 0 0 40 5 0 0 0.5".to_string(),
        gnd((112, 112)),
        "226 200 32 328 80 0".to_string(),
        wire((112, 32), (200, 32)),
        wire((112, 48), (200, 48)),
        wire((112, 64), (200, 64)),
        wire((112, 80), (200, 80)),
    ])
}
const ENABLE: usize = 0;
const MS1: usize = 1;
const MS2: usize = 2;
const STEP: usize = 4;
const DIR: usize = 5;

fn pulse_step(c: &mut Circuit, times: usize) {
    for _ in 0..times {
        set(c, STEP, true);
        set(c, STEP, false);
    }
}

#[test]
fn every_step_pulse_moves_the_motor_by_the_selected_step() {
    let mut c = Circuit::new(&driver_bench());
    assert!(
        c.sim.bad_connection_list.is_empty(),
        "{:?}",
        c.sim.bad_connection_list
    );
    c.run(5);
    c.assert_clean();
    assert_eq!(info(&c, ElmKind::A4988)[0], "A4988 stepper driver");
    assert_eq!(info(&c, ElmKind::A4988)[1], "full step");
    assert_eq!(info(&c, ElmKind::A4988)[3], "outputs on");
    assert_eq!(position(&c), 0.0);

    // DIR high turns the motor clockwise, as in Wokwi.
    set(&mut c, DIR, true);
    pulse_step(&mut c, 4);
    assert_eq!(position(&c), 4.0);
    assert!((angle(&c) - 7.2).abs() < 1e-9);
    set(&mut c, DIR, false);
    pulse_step(&mut c, 2);
    assert_eq!(position(&c), 2.0);

    // Half steps, then quarter steps: the motor shows half steps, so two
    // quarter-step pulses move it one half step.
    set(&mut c, MS1, true);
    assert_eq!(info(&c, ElmKind::A4988)[1], "1/2 step");
    pulse_step(&mut c, 2);
    assert_eq!(position(&c), 1.0);
    set(&mut c, MS1, false);
    set(&mut c, MS2, true);
    assert_eq!(info(&c, ElmKind::A4988)[1], "1/4 step");
    pulse_step(&mut c, 2);
    assert_eq!(position(&c), 0.5);
    set(&mut c, MS2, false);
    c.assert_clean();
}

#[test]
fn a_disabled_driver_keeps_counting_and_the_motor_catches_up() {
    let mut c = Circuit::new(&driver_bench());
    c.run(5);
    set(&mut c, DIR, true);
    pulse_step(&mut c, 1);
    assert_eq!(position(&c), 1.0);

    // ENABLE high lets go of the coils; the translator still counts.
    set(&mut c, ENABLE, true);
    assert_eq!(info(&c, ElmKind::A4988)[3], "outputs off (ENABLE high)");
    assert_eq!(info(&c, ElmKind::StepperMotor)[3], "coils off");
    pulse_step(&mut c, 1);
    assert_eq!(position(&c), 1.0, "nothing drives the motor");
    set(&mut c, ENABLE, false);
    assert_eq!(position(&c), 2.0);
    c.assert_clean();
}

#[test]
fn without_motor_power_or_out_of_reset_the_motor_stays_put() {
    // No VMOT: the driver counts, but its outputs have nothing to drive with.
    let no_vmot = driver_bench().replace("R 112 0 160 0 0 0 40 12 0 0 0.5", "g 112 0 160 0 0");
    let mut c = Circuit::new(&no_vmot);
    c.run(5);
    set(&mut c, DIR, true);
    pulse_step(&mut c, 3);
    assert_eq!(position(&c), 0.0);
    assert_eq!(info(&c, ElmKind::A4988)[3], "no motor supply (VMOT)");

    // RESET left floating holds the driver in reset: STEP is ignored.
    let floating_reset = driver_bench().replace(&format!("{}\n", wire((0, 64), (0, 80))), "");
    let mut c = Circuit::new(&floating_reset);
    c.run(5);
    assert_eq!(info(&c, ElmKind::A4988)[3], "held in reset (RESET low)");
    set(&mut c, DIR, true);
    pulse_step(&mut c, 3);
    assert_eq!(position(&c), 0.0);
    c.assert_clean();
}

// ---------------------------------------------------------------------------
// Driven by a sketch
// ---------------------------------------------------------------------------

use circuit_core::avr;

/// `a4988_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7): 200 steps with DIR high at 2000 steps
/// a second, a pause, then 50 steps back, on STEP D2 and DIR D3.
const A4988_HEX: &str = include_str!("fixtures/a4988_uno.hex");

/// `stepper_coils_uno.ino.txt`, compiled the same way: a motor straight on
/// D8..D11 (A+, A-, B+, B-), walked through the Stepper library's four-wire
/// sequence one `digitalWrite` at a time: 100 steps forward, 30 back.
const STEPPER_COILS_HEX: &str = include_str!("fixtures/stepper_coils_uno.hex");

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

/// A board running `hex`, an A4988 at (-400, 0) and a motor beside it wired
/// as in `driver_bench`, STEP (D2) and DIR (D3) reaching the driver over
/// labelled nets. `order` lists the three element lines in the order the file
/// carries them.
fn board_driver_motor(hex: &str, cycles_per_step: u32, order: [usize; 3]) -> String {
    let lines = [
        uno(hex, cycles_per_step),
        "227 -400 0 -288 112 0".to_string(),
        "226 -200 32 -72 80 0".to_string(),
    ];
    let mut parts: Vec<String> = order.iter().map(|&i| lines[i].clone()).collect();
    parts.extend([
        net((0, 48), "STEP"),
        net((0, 64), "DIR"),
        net((-400, 96), "STEP"),
        net((-400, 112), "DIR"),
        wire((-400, 64), (-400, 80)),
        "R -288 0 -248 0 0 0 40 12 0 0 0.5".to_string(),
        gnd((-288, 16)),
        "R -288 96 -248 96 0 0 40 5 0 0 0.5".to_string(),
        gnd((-288, 112)),
        wire((-288, 32), (-200, 32)),
        wire((-288, 48), (-200, 48)),
        wire((-288, 64), (-200, 64)),
        wire((-288, 80), (-200, 80)),
    ]);
    join(&parts)
}

/// Run `c` on to step `until`, counting from `done`, and check where the
/// motor and the driver's translator have got to.
fn run_to(c: &mut Circuit, done: &mut u32, until: u32, steps: f64, what: &str) {
    c.run(until - *done);
    *done = until;
    c.assert_clean();
    assert_eq!(position(c), steps, "{what}: motor at step {until}");
    assert_eq!(
        info(c, ElmKind::A4988)[2],
        format!("position = {steps} steps"),
        "{what}: driver at step {until}"
    );
}

#[test]
fn a_sketch_turns_the_motor_through_the_driver_whatever_order_the_parts_are_in() {
    // At 65536 cycles a step, eight STEP pulses fit in each timestep, which
    // is two whole turns of the coil sequence: read as voltages at the step's
    // end the motor would not seem to move at all. Stepped once in the first
    // order: 200 steps reached at step 25, back to 150 at step 56, with the
    // motor level with the driver's count at every step.
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [2, 0, 1]] {
        let what = format!("{order:?}");
        let mut c = Circuit::new(&board_driver_motor(A4988_HEX, 65536, order));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{what}: {:?}",
            c.sim.bad_connection_list
        );
        let mut done = 0;
        run_to(&mut c, &mut done, 37, 200.0, &what);
        assert_eq!(angle(&c), 0.0, "{what}: one whole turn");
        run_to(&mut c, &mut done, 70, 150.0, &what);
        assert_eq!(angle(&c), 270.0, "{what}");
    }
}

#[test]
fn at_the_example_boards_cycle_count_the_motor_keeps_up_too() {
    // 8000 cycles a step is one STEP pulse a timestep. Stepped once: 200
    // steps reached at step 200, the steps back begin at step 404 and end at
    // step 453.
    let mut c = Circuit::new(&board_driver_motor(A4988_HEX, 8000, [0, 1, 2]));
    let mut done = 0;
    run_to(&mut c, &mut done, 300, 200.0, "8000");
    run_to(&mut c, &mut done, 500, 150.0, "8000");
}

/// A board running `hex` with a motor on D8 (A+), D9 (A-), D10 (B+) and D11
/// (B-) over labelled nets, the board's line first or the motor's. (No `+`
/// in the net names: the file format splits tokens on it.)
fn board_and_motor(hex: &str, motor_first: bool) -> String {
    let mut parts = vec![uno(hex, 65536), "226 -200 128 -72 176 0".to_string()];
    if motor_first {
        parts.reverse();
    }
    parts.extend([
        net((0, 144), "A_PLUS"),
        net((0, 160), "A_MINUS"),
        net((0, 176), "B_PLUS"),
        net((0, 192), "B_MINUS"),
        net((-200, 128), "A_MINUS"),
        net((-200, 144), "A_PLUS"),
        net((-200, 160), "B_PLUS"),
        net((-200, 176), "B_MINUS"),
    ]);
    join(&parts)
}

#[test]
fn a_sketch_walks_a_motor_wired_straight_to_its_pins() {
    // Two full steps a timestep, each one digitalWrite at a time. Stepped
    // once: the first pattern ends at 0.5 — the rotor feels A+ alone before
    // B+ joins it — then 100 steps on reach 100.5 at step 52, and the 30 back
    // end at 70.5 at step 80.
    for motor_first in [false, true] {
        let mut c = Circuit::new(&board_and_motor(STEPPER_COILS_HEX, motor_first));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{:?}",
            c.sim.bad_connection_list
        );
        c.run(58);
        c.assert_clean();
        assert_eq!(position(&c), 100.5, "motor first: {motor_first}");
        c.run(90 - 58);
        c.assert_clean();
        assert_eq!(position(&c), 70.5, "motor first: {motor_first}");
    }
}

/// `stepper_lib_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno`
/// 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7) against Stepper 1.1.3: 100 steps
/// at 120 rpm, a pause, 40 steps back, on D8..D11.
const STEPPER_LIB_HEX: &str = include_str!("fixtures/stepper_lib_uno.hex");

/// `accelstepper_uno.ino.txt`, compiled the same way against AccelStepper
/// 1.64: an A4988 on STEP D2 and DIR D3, `runToNewPosition(400)` then
/// `runToNewPosition(100)` at up to 2000 steps/s and 8000 steps/s².
const ACCELSTEPPER_HEX: &str = include_str!("fixtures/accelstepper_uno.hex");

#[test]
fn the_stepper_library_walks_the_motor_through_its_four_wires() {
    // The library's first step writes pattern 1 (0110) one wire at a time
    // onto a motor whose wires were all low, and the rotor feels A- alone
    // before B+ joins it: half a step back. Stepped once, 98.5 at step 62,
    // the steps back from step 86, and 58.5 at step 110.
    for motor_first in [false, true] {
        let mut c = Circuit::new(&board_and_motor(STEPPER_LIB_HEX, motor_first));
        c.run(75);
        c.assert_clean();
        assert_eq!(position(&c), 98.5, "motor first: {motor_first}");
        c.run(140 - 75);
        c.assert_clean();
        assert_eq!(position(&c), 58.5, "motor first: {motor_first}");
    }
}

#[test]
fn accelstepper_ramps_the_driver_out_and_back_on_time() {
    // Worked through AccelStepper's own recurrence on the host, the move to
    // 400 takes 0.426 s of firmware and the move back 0.367 s. Stepped once
    // at 65536 cycles a step (4.096 ms), 400 was reached at step 105 and 100
    // at step 195. The timing is part of the test: with SBC's Z flag wrong,
    // the library's float arithmetic came out wrong and the first move took
    // until step 181.
    let mut c = Circuit::new(&board_driver_motor(ACCELSTEPPER_HEX, 65536, [0, 1, 2]));
    let mut furthest = (0.0, 0);
    for step in 1..=230 {
        c.run(1);
        let p = position(&c);
        if p > furthest.0 {
            furthest = (p, step);
        }
    }
    c.assert_clean();
    assert_eq!(furthest.0, 400.0, "it goes out to 400 and no further");
    assert!(
        (100..=110).contains(&furthest.1),
        "400 reached at step {}",
        furthest.1
    );
    assert_eq!(position(&c), 100.0);
    assert_eq!(info(&c, ElmKind::A4988)[2], "position = 100 steps");
}

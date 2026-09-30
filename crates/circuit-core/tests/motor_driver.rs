// SPDX-License-Identifier: GPL-2.0-or-later
//! The L298N motor driver module, from fixed logic levels and from a sketch.
//!
//! `l298n_uno.hex` is `l298n_uno.ino.txt` next to it, compiled by
//! arduino-cli (`arduino:avr:uno` 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7).

mod harness;

use circuit_core::avr;
use circuit_core::elm::ElmKind;
use harness::*;

/// The module at (0, 0): ENA, IN1..IN4, ENB, +12V, GND down the left edge,
/// OUT1..OUT4 on the right at x = 160, level with IN1..IN4.
const MODULE: &str = "255 0 0 160 112 0";
const OUT1: (i32, i32) = (160, 16);
const OUT2: (i32, i32) = (160, 32);
const OUT3: (i32, i32) = (160, 48);

fn rail(p: (i32, i32), volts: f64) -> String {
    format!(
        "R {} {} {} {} 0 0 40 {volts} 0 0 0.5",
        p.0,
        p.1,
        p.0 - 40,
        p.1
    )
}

/// The module on 12 V with a 10 Ω load across OUT1–OUT2, and ENA, IN1 and
/// IN2 tied to 5 V or ground as given.
fn bench(ena: bool, in1: bool, in2: bool) -> String {
    let level = |p: (i32, i32), high: bool| if high { rail(p, 5.0) } else { gnd(p) };
    join(&[
        MODULE.to_string(),
        level((0, 0), ena),
        level((0, 16), in1),
        level((0, 32), in2),
        rail((0, 96), 12.0),
        gnd((0, 112)),
        res(OUT1, (208, 16), 10.0),
        wire((208, 16), (208, 32)),
        wire((208, 32), (192, 32)),
        wire((192, 32), OUT2),
    ])
}

fn across(c: &Circuit) -> f64 {
    c.v(OUT1.0, OUT1.1) - c.v(OUT2.0, OUT2.1)
}

#[test]
fn the_inputs_steer_the_current_through_the_load() {
    // 12 V across 10 Ω and two 1 Ω switches.
    let full = 12.0 * 10.0 / 12.0;
    let mut c = Circuit::new(&bench(true, true, false));
    c.run(3);
    assert_close(across(&c), full, 1e-6, "forward");
    assert!(max_kcl_residual(&c) < 1e-9, "{:?}", kcl_residual(&c));
    let mut c = Circuit::new(&bench(true, false, true));
    c.run(3);
    assert_close(across(&c), -full, 1e-6, "reverse");
    let mut c = Circuit::new(&bench(true, true, true));
    c.run(3);
    assert_abs(across(&c), 0.0, 1e-6, "both high: brake");
    c.assert_clean();
}

#[test]
fn with_its_enable_low_a_bridge_lets_go() {
    let mut c = Circuit::new(&bench(false, true, false));
    c.run(3);
    assert_abs(across(&c), 0.0, 1e-6, "no drive");
    let i = c.elm(ElmKind::L298n);
    let mut info = vec![String::new(); 8];
    c.sim.elms[i].get_info(&mut info);
    assert_eq!(info[1], "A: off");
    assert_eq!(info[2], "B: off");
    // Bridge B has nothing on its enable either: OUT3 floats half way
    // between its two 1 GΩ leaks.
    assert_abs(c.v(OUT3.0, OUT3.1), 6.0, 1e-3, "OUT3 floating");
}

#[test]
fn the_supply_current_comes_in_through_the_12v_post() {
    let mut c = Circuit::new(&bench(true, true, false));
    c.run(3);
    let i = c.elm(ElmKind::L298n);
    let into_supply = c.sim.elms[i].get_current_into_node(6);
    // 1 A flows out of the +12V post's node into the module.
    assert_close(-into_supply, 1.0, 1e-6, "supply current");
}

#[test]
fn a_dc_motor_on_bridge_a_turns_either_way() {
    // The magnetics tests' quick motor (R = 1 Ω, K = Kb = 0.15, b = 0.05)
    // from OUT1 to OUT2. In the steady state the armature current is the
    // bridge's 12 V over the two 1 Ω switches, the winding and the back EMF
    // term K·Kb/b: 12 / 3.45 A.
    let motor = |ena: bool, in1: bool, in2: bool| {
        let level = |p: (i32, i32), high: bool| if high { rail(p, 5.0) } else { gnd(p) };
        join(&[
            MODULE.to_string(),
            level((0, 0), ena),
            level((0, 16), in1),
            level((0, 32), in2),
            rail((0, 96), 12.0),
            gnd((0, 112)),
            wire(OUT1, (224, 16)),
            "415 224 16 224 80 0 0.001 1 0.15 0.15 0.0001 0.05 1 0".to_string(),
            wire((224, 80), (192, 80)),
            wire((192, 80), (192, 32)),
            wire((192, 32), OUT2),
        ])
    };
    let i_full = 12.0 / (2.0 + 1.0 + 0.15 * 0.15 / 0.05);
    let mut fwd = Circuit::new(&motor(true, true, false));
    fwd.run(4000); // 20 ms
    fwd.assert_clean();
    let m = fwd.elm(ElmKind::DcMotor);
    assert_close(fwd.current(m), i_full, 5e-3, "forward");
    let mut rev = Circuit::new(&motor(true, false, true));
    rev.run(4000);
    let m = rev.elm(ElmKind::DcMotor);
    assert_close(rev.current(m), -i_full, 5e-3, "reverse");
    let mut off = Circuit::new(&motor(false, true, false));
    off.run(4000);
    let m = off.elm(ElmKind::DcMotor);
    assert_abs(off.current(m), 0.0, 1e-6, "disabled");
}

const L298N_HEX: &str = include_str!("fixtures/l298n_uno.hex");

/// The Uno at (-400, 0) runs `l298n_uno.ino.txt`: IN1 on D8, IN2 on D7 and
/// ENA on D9 through labels, stepping `analogWrite(9, …)` through 255, 191,
/// 64 and then reversing at 128.
#[test]
fn a_sketch_sets_the_speed_with_pwm_on_ena() {
    let img = avr::parse_hex(L298N_HEX).expect("the fixture parses");
    let uno = format!(
        "217 -400 0 -224 240 0 16000 {} {}",
        img.start,
        avr::b64_encode(&img.bytes)
    );
    let d = |n: i32| (-400, 16 + 16 * n);
    let net =
        |p: (i32, i32), name: &str| format!("207 {} {} {} {} 0 {name}", p.0, p.1, p.0 - 16, p.1);
    let body = join(&[
        uno,
        MODULE.to_string(),
        net((0, 0), "ENA"),
        net((0, 16), "IN1"),
        net((0, 32), "IN2"),
        net(d(9), "ENA"),
        net(d(8), "IN1"),
        net(d(7), "IN2"),
        rail((0, 96), 12.0),
        gnd((0, 112)),
        res(OUT1, (208, 16), 10.0),
        wire((208, 16), (208, 32)),
        wire((208, 32), (192, 32)),
        wire((192, 32), OUT2),
    ]);
    let mut c = Circuit::with_options("$ 1 0.001 10.20027730826997 50 5 50 0.00000000005", &body);
    assert!(c.sim.bad_connection_list.is_empty());
    let full = 12.0 * 10.0 / 12.0;
    // The sketch holds each setting for 100 ms; sample in the middle, and
    // every step there to see the reading is steady, not flickering with the
    // 490 Hz PWM against the 1 ms step.
    let mut done = 0;
    let mut settle_and_read = |from: u32, what: &str| -> f64 {
        c.run(from - done);
        done = from + 20;
        let mut lo = f64::MAX;
        let mut hi = f64::MIN;
        for _ in 0..20 {
            c.run(1);
            lo = lo.min(across(&c));
            hi = hi.max(across(&c));
        }
        // Edges are stamped at instruction boundaries, a few cycles in a
        // 32 640-cycle period: a few parts in 10⁴ of jitter.
        assert!(hi - lo < 2e-3, "{what}: {lo}..{hi}");
        (hi + lo) / 2.0
    };
    let read = [
        settle_and_read(50, "255"),
        settle_and_read(150, "191"),
        settle_and_read(250, "64"),
        settle_and_read(350, "rev"),
    ];
    c.assert_clean();
    assert_close(read[0], full, 1e-3, "analogWrite 255");
    assert_close(read[1], full * 191.0 / 255.0, 1e-3, "analogWrite 191");
    assert_close(read[2], full * 64.0 / 255.0, 1e-3, "analogWrite 64");
    assert_close(read[3], -full * 128.0 / 255.0, 1e-3, "reverse at 128");
}

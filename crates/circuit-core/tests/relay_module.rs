// SPDX-License-Identifier: GPL-2.0-or-later
//! The one-channel relay module, from fixed levels and from a sketch.
//!
//! `blink_uno.hex` is `blink_uno.ino.txt` next to it: D13 high and low for
//! 500 ms each.

mod harness;

use circuit_core::avr;
use circuit_core::elm::ElmKind;
use harness::*;

/// The module at (0, 0): VCC, GND, IN down the left; NO, COM, NC down the
/// right at x = 160. COM on a 12 V rail, NO and NC each through 100 Ω to
/// ground.
const NO: (i32, i32) = (160, 0);
const NC: (i32, i32) = (160, 32);

fn contacts() -> Vec<String> {
    vec![
        "R 160 16 200 16 0 0 40 12 0 0 0.5".to_string(),
        res(NO, (224, 0), 100.0),
        gnd((224, 0)),
        res(NC, (224, 32), 100.0),
        gnd((224, 32)),
    ]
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

/// The module with VCC at `supply`, IN tied as given (`None`: left open).
fn bench(active_low: bool, supply: f64, input: Option<f64>) -> String {
    let mut parts = vec![
        format!("259 0 0 160 32 0 {}", u8::from(active_low)),
        rail((0, 0), supply),
        gnd((0, 16)),
    ];
    match input {
        Some(0.0) => parts.push(gnd((0, 32))),
        Some(v) => parts.push(rail((0, 32), v)),
        None => {}
    }
    parts.extend(contacts());
    join(&parts)
}

/// 12 V across 100 Ω and a 50 mΩ contact.
const CLOSED: f64 = 12.0 * 100.0 / 100.05;

fn is_on(c: &Circuit) -> bool {
    let mut info = vec![String::new(); 8];
    c.sim.elms[c.elm(ElmKind::RelayModule)].get_info(&mut info);
    info[1].starts_with("on")
}

#[test]
fn a_low_in_pulls_the_relay_in_and_moves_com_to_no() {
    let mut c = Circuit::new(&bench(true, 5.0, None));
    c.run(3);
    assert!(!is_on(&c), "IN open: off");
    assert_close(c.v(NC.0, NC.1), CLOSED, 1e-6, "COM–NC closed");
    assert_abs(c.v(NO.0, NO.1), 0.0, 1e-5, "NO open");
    let mut c = Circuit::new(&bench(true, 5.0, Some(0.0)));
    c.run(3);
    assert!(is_on(&c));
    assert_close(c.v(NO.0, NO.1), CLOSED, 1e-6, "COM–NO closed");
    assert_abs(c.v(NC.0, NC.1), 0.0, 1e-5, "NC open");
    // The coil's 70 Ω and the optocoupler's 1 kΩ from 5 V.
    let i = c.elm(ElmKind::RelayModule);
    let from_vcc = -c.sim.elms[i].get_current_into_node(0);
    assert_close(from_vcc, 5.0 / 70.0 + 5.0 / 1000.0, 1e-6, "supply current");
    assert!(max_kcl_residual(&c) < 1e-9, "{:?}", kcl_residual(&c));
    c.assert_clean();
}

#[test]
fn a_high_in_leaves_the_usual_module_off_and_turns_the_other_kind_on() {
    let mut c = Circuit::new(&bench(true, 5.0, Some(5.0)));
    c.run(3);
    assert!(!is_on(&c), "active-low with IN high");
    let mut c = Circuit::new(&bench(false, 5.0, Some(5.0)));
    c.run(3);
    assert!(is_on(&c), "active-high with IN high");
    let mut c = Circuit::new(&bench(false, 5.0, None));
    c.run(3);
    assert!(!is_on(&c), "active-high with IN open: the pull-down");
}

#[test]
fn without_a_supply_the_relay_stays_off() {
    let mut c = Circuit::new(&bench(true, 3.0, Some(0.0)));
    c.run(3);
    assert!(!is_on(&c), "3 V is below the 3.5 V it needs");
}

const BLINK_HEX: &str = include_str!("fixtures/blink_uno.hex");

#[test]
fn a_sketch_clicks_the_relay_on_and_off() {
    // D13 (post 13 at (-400, 224)) to IN through a label; the usual module
    // is on while D13 is low.
    let img = avr::parse_hex(BLINK_HEX).expect("the fixture parses");
    let mut parts = vec![
        format!(
            "217 -400 0 -224 240 0 16000 {} {}",
            img.start,
            avr::b64_encode(&img.bytes)
        ),
        "259 0 0 160 32 0 1".to_string(),
        rail((0, 0), 5.0),
        gnd((0, 16)),
        "207 0 32 -16 32 0 RELAY".to_string(),
        "207 -400 224 -416 224 0 RELAY".to_string(),
    ];
    parts.extend(contacts());
    let mut c = Circuit::with_options(
        "$ 1 0.001 10.20027730826997 50 5 50 0.00000000005",
        &join(&parts),
    );
    assert!(c.sim.bad_connection_list.is_empty());
    // Sample in the middle of each half second.
    let mut seen = Vec::new();
    for _ in 0..4 {
        c.run(250);
        seen.push(is_on(&c));
        c.run(250);
    }
    c.assert_clean();
    assert_eq!(seen, [false, true, false, true], "D13 high, low, high, low");
}

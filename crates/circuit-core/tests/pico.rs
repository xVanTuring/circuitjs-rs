// SPDX-License-Identifier: GPL-2.0-or-later
//! End-to-end tests for the Raspberry Pi Pico board, running real firmware.
//!
//! The fixtures in `fixtures/rp2040/` are the `.ino.txt` sketches beside
//! them compiled by arduino-cli 1.5.1 for `rp2040:rp2040:rpipico` (arduino-
//! pico 6.1.0, pico-sdk 2.x, GCC 16.1) with the default options (2 MiB
//! flash, no filesystem, 200 MHz, `-Os`), plus `usbstack=nousb` unless the
//! name says `usb`. They cover the bootrom model, boot2, the SDK's
//! start-up (resets, clocks, PLLs, the alarm pool), arduino-pico's `main`
//! and the pins.

mod harness;

use circuit_core::elm::pico::PicoElm;
use circuit_core::elm::{Elm, ElmKind};
use harness::*;

/// `fixtures/rp2040/blink.ino.txt`: GP25 and GP15 toggle every 100 ms.
const BLINK: &[u8] = include_bytes!("fixtures/rp2040/blink.uf2");

/// Half a millisecond of firmware per 5 µs timestep: the board runs a
/// hundred times slower than the circuit's clock, which keeps these tests to
/// a few thousand steps. The pin timing the firmware sees is unchanged.
const NS_PER_STEP: i64 = 500_000;

/// The board line anchored at (0, 0), carrying `file` as an upload.
fn board_line(file: &[u8]) -> String {
    let mut e = PicoElm::new(0, 0);
    e.ns_per_step = NS_PER_STEP;
    e.load_firmware_bin(file).expect("the firmware boots");
    e.dump()
}

/// Pin 20, GP15, is the left column's last post: (0, 16 + 19 × 16). A
/// 10 kΩ load takes it to ground.
const GP15: (i32, i32) = (0, 320);

fn blink_circuit() -> Circuit {
    let body = join(&[
        board_line(BLINK),
        res(GP15, (-32, 320), 10_000.0),
        gnd((-32, 320)),
    ]);
    Circuit::new(&body)
}

#[test]
fn an_empty_board_sits_quietly_in_a_circuit() {
    let body = join(&[
        "240 0 0 160 336 0 5000 -".to_string(),
        res(GP15, (-32, 320), 10_000.0),
        gnd((-32, 320)),
    ]);
    let mut c = Circuit::new(&body);
    c.run(20);
    c.assert_clean();
    let b = c.elm(ElmKind::RaspberryPiPico);
    assert!(c.sim.elms[b].firmware_info().is_none());
    assert_close(
        c.v(GP15.0, GP15.1),
        0.0,
        1e-6,
        "a pulled-down pad reads zero",
    );
}

#[test]
fn the_board_blinks_gp15_into_its_load() {
    let mut c = blink_circuit();
    let mut edges = Vec::new();
    let mut high = false;
    for step in 0..1_000u32 {
        c.run(1);
        let v = c.v(GP15.0, GP15.1);
        if (v > 1.65) != high {
            high = !high;
            edges.push((step, high, v));
        }
    }
    c.assert_clean();
    assert!(edges.len() >= 4, "{edges:?}");
    // A driven pad is 3.3 V through 1 Ω into 10 kΩ.
    let (_, _, v_high) = edges[0];
    assert_close(v_high, 3.3 * 10_000.0 / 10_001.0, 1e-6, "high level");
    // delay(100) is 200 steps of half a millisecond.
    for pair in edges.windows(2).take(3) {
        let gap = pair[1].0 - pair[0].0;
        assert!((199..=201).contains(&gap), "gap {gap} steps in {edges:?}");
    }
    // The on-board LED blinks with it.
    let b = c.elm(ElmKind::RaspberryPiPico);
    let mut info = vec![String::new(); 8];
    c.sim.elms[b].get_info(&mut info);
    assert!(info[4].starts_with("clk_sys 200 MHz, LED "), "{info:?}");
    let info = c.sim.elms[b].firmware_info().unwrap();
    assert!(
        info.contains("KiB flash") && info.ends_with("200 MHz"),
        "{info}"
    );
}

#[test]
fn the_firmware_survives_save_and_reload() {
    let mut c = blink_circuit();
    let text = c.dump();
    assert_eq!(
        text,
        Circuit::from_text(&text).dump(),
        "dump is a fixed point"
    );
    // Only the used flash sectors travel: the 110 KiB image packs smaller
    // than the 2 MiB flash by far.
    assert!(text.len() < 200_000, "{} bytes", text.len());
    c.reload();
    let mut toggles = 0;
    let mut high = false;
    for _ in 0..500 {
        c.run(1);
        let now_high = c.v(GP15.0, GP15.1) > 1.65;
        if now_high != high {
            high = now_high;
            toggles += 1;
        }
    }
    assert!(toggles >= 2, "blinks after a reload: {toggles}");
}

#[test]
fn holding_run_low_stops_the_board() {
    // RUN is pin 30, the right column's eleventh post: (160, 16 + 10 × 16).
    let body = join(&[
        board_line(BLINK),
        res(GP15, (-32, 320), 10_000.0),
        gnd((-32, 320)),
        res((160, 176), (192, 176), 1.0),
        gnd((192, 176)),
    ]);
    let mut c = Circuit::new(&body);
    c.run(600);
    assert!(c.v(160, 176) < 0.1, "RUN pulled low: {}", c.v(160, 176));
    assert!(c.v(GP15.0, GP15.1) < 0.1, "held in reset, never drives");
    let b = c.elm(ElmKind::RaspberryPiPico);
    let mut info = vec![String::new(); 8];
    c.sim.elms[b].get_info(&mut info);
    assert_eq!(info[2], "time: 0.000000 s", "no firmware time passes");
}

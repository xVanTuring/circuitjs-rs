// SPDX-License-Identifier: GPL-2.0-or-later
//! Register-file I²C devices read and written by sketches on the Uno.
//!
//! The fixtures are the `.ino.txt` sketches next to them, compiled by
//! arduino-cli (`arduino:avr:uno` 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7).
//! Both drive the device with plain `Wire` calls: write the register
//! number, then read on from it — the exchange a queued read could not
//! answer, since the read comes in the same run as the write that says what
//! to read.

mod harness;

use circuit_core::avr;
use circuit_core::elm::ElmKind;
use harness::*;

/// 1 ms timesteps, so a second of firmware is a thousand steps and the
/// clock's second is the simulation's.
const OPTIONS: &str = "$ 1 0.001 10.20027730826997 50 5 50 0.00000000005";

fn uno(hex: &str) -> String {
    let img = avr::parse_hex(hex).expect("the fixture parses");
    format!(
        "217 0 0 176 240 0 16000 {} {}",
        img.start,
        avr::b64_encode(&img.bytes)
    )
}

/// A module at (400, 64) — GND, VCC, SDA, SCL (and AD0) down its left edge —
/// with SDA and SCL wired straight across from A4 (176, 96) and A5
/// (176, 112), a 5 V rail on VCC and ground on GND.
fn with_module(hex: &str, module: &str) -> String {
    join(&[
        uno(hex),
        module.to_string(),
        wire((176, 96), (400, 96)),
        wire((176, 112), (400, 112)),
        "R 400 80 360 80 0 0 40 5 0 0 0.5".to_string(),
        gnd((400, 64)),
    ])
}

fn printed(c: &mut Circuit, steps: u32) -> String {
    let b = c.elm(ElmKind::ArduinoUno);
    let mut text = String::new();
    for _ in 0..steps {
        c.run(1);
        let out = c.sim.elms[b].take_serial().expect("a console");
        text.push_str(&String::from_utf8(out).unwrap());
    }
    text
}

const DS3231_HEX: &str = include_str!("fixtures/ds3231_uno.hex");

#[test]
fn a_sketch_reads_sets_and_keeps_reading_the_ds3231() {
    // The module starts at 2026-10-01 08:30:15 and 23.75 °C.
    let start = 1_790_843_415.0; // 2026-10-01 08:30:15 UTC
    let module = format!("246 400 64 528 112 0 {start} 23.75");
    let mut c = Circuit::with_options(OPTIONS, &with_module(DS3231_HEX, &module));
    assert!(c.sim.bad_connection_list.is_empty());
    // setup() and three seconds of loop().
    let text = printed(&mut c, 3500);
    c.assert_clean();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines,
        [
            "2026-10-01 08:30:15",
            "2030-02-28 23:59:58",
            "T=23.75",
            "2030-02-28 23:59:59",
            "2030-03-01 00:00:00",
            "2030-03-01 00:00:01",
        ],
        "{text:?}"
    );
    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Ds3231)].get_info(&mut info);
    assert!(info[1].starts_with("2030-03-01 00:00:0"), "{}", info[1]);
}

const DS1307_HEX: &str = include_str!("fixtures/ds1307_uno.hex");

#[test]
fn a_sketch_starts_a_halted_ds1307_and_uses_its_ram() {
    // A new chip: halted at 2026-10-01 08:30:15.
    let start = 1_790_843_415.0;
    let module = format!("257 400 64 528 112 0 {start} 0");
    let mut c = Circuit::with_options(OPTIONS, &with_module(DS1307_HEX, &module));
    assert!(c.sim.bad_connection_list.is_empty());
    let text = printed(&mut c, 2500);
    c.assert_clean();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines,
        [
            "halted",
            "ram 5A",
            "2030-02-28 23:59:58",
            "2030-02-28 23:59:59",
            "2030-03-01 00:00:00",
        ],
        "{text:?}"
    );
    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Ds1307)].get_info(&mut info);
    assert_eq!(info[2], "running");
}

#[test]
fn a_running_ds1307_keeps_its_time() {
    let start = 1_790_843_415.0;
    let module = format!("257 400 64 528 112 0 {start} 1");
    let mut c = Circuit::with_options(OPTIONS, &with_module(DS1307_HEX, &module));
    let text = printed(&mut c, 1500);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines,
        [
            "running",
            "ram 5A",
            "2026-10-01 08:30:15",
            "2026-10-01 08:30:16"
        ],
        "{text:?}"
    );
}

#[test]
fn a_ds3231_with_sda_unwired_answers_nothing() {
    // Nothing acknowledges and Wire has no bytes to hand over; the sketch
    // decodes the 0xFF that `read()` then gives through its BCD masks:
    // seconds 0x7F → 85, minutes 0xFF → 165, hours 0x3F → 45, month
    // 0x1F → 25.
    let module = "246 400 64 528 112 0 0 25";
    let body = with_module(DS3231_HEX, module).replace("w 176 96 400 96 0\n", "");
    let mut c = Circuit::with_options(OPTIONS, &body);
    let text = printed(&mut c, 50);
    assert!(text.starts_with("20165-25-165 45:165:85\r\n"), "{text:?}");
}

#[test]
fn a_ds3231_on_labelled_nets_is_on_the_boards_bus() {
    // SDA and SCL reach the module through labels instead of wires: a label
    // and its post are one signal under two node numbers, and the bus has
    // to treat them as one.
    let start = 1_790_843_415.0; // 2026-10-01 08:30:15 UTC
    let body = join(&[
        uno(DS3231_HEX),
        format!("246 400 64 528 112 0 {start} 20"),
        "207 176 96 192 96 0 SDA".to_string(),
        "207 176 112 192 112 0 SCL".to_string(),
        "207 400 96 384 96 0 SDA".to_string(),
        "207 400 112 384 112 0 SCL".to_string(),
        "R 400 80 360 80 0 0 40 5 0 0 0.5".to_string(),
        gnd((400, 64)),
    ]);
    let mut c = Circuit::with_options(OPTIONS, &body);
    let text = printed(&mut c, 100);
    assert!(text.starts_with("2026-10-01 08:30:15\r\n"), "{text:?}");
}

const MPU6050_HEX: &str = include_str!("fixtures/mpu6050_uno.hex");

#[test]
fn a_sketch_wakes_the_mpu6050_and_reads_its_scaled_values() {
    // 0.5, −1 and 1 g; 250, 0 and −125 °/s; 36.53 °C, which is zero counts.
    // At ±2 g a g is 16384 counts and at ±250 °/s a degree a second is 131;
    // at ±8 g a g is 4096.
    let module = "247 400 64 536 128 0 0.5 -1 1 250 0 -125 36.53";
    let mut c = Circuit::with_options(OPTIONS, &with_module(MPU6050_HEX, module));
    assert!(c.sim.bad_connection_list.is_empty());
    let text = printed(&mut c, 100);
    c.assert_clean();
    assert_eq!(
        text.lines().collect::<Vec<_>>(),
        [
            "who 68",
            "8192 -16384 16384 0 32750 0 -16375",
            "2048 -4096 4096",
        ],
        "{text:?}"
    );
}

#[test]
fn ad0_high_moves_the_mpu6050_to_0x69() {
    // AD0 tied to the 5 V rail: the sketch, which talks to 0x68, reads the
    // released bus.
    let module = "247 400 64 536 128 0 0 0 1 0 0 0 25";
    let body = join(&[
        with_module(MPU6050_HEX, module),
        wire((400, 128), (360, 128)),
        "R 360 128 320 128 0 0 40 5 0 0 0.5".to_string(),
    ]);
    let mut c = Circuit::with_options(OPTIONS, &body);
    let text = printed(&mut c, 100);
    assert!(text.starts_with("who FF"), "{text:?}");
    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Mpu6050)].get_info(&mut info);
    assert_eq!(info[0], "MPU-6050 at 0x69");
}

const BMP280_HEX: &str = include_str!("fixtures/bmp280_uno.hex");

/// A BMP280 module at (400, 64) — GND, VCC, SDA, SCL, SDO — at `celsius`
/// and `hpa`.
fn bmp280(celsius: f64, hpa: f64) -> String {
    format!("251 400 64 528 128 0 {celsius} {hpa}")
}

/// A sketch line "T=<0.01 °C> P=<Pa> mode=<m> wait=<ms>" as its numbers.
fn bmp_line(line: &str) -> (i32, u32, u32, u32) {
    let field = |name: &str| -> i64 {
        line.split(' ')
            .find_map(|f| f.strip_prefix(name))
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("{name} in {line:?}"))
    };
    (
        field("T=") as i32,
        field("P=") as u32,
        field("mode=") as u32,
        field("wait=") as u32,
    )
}

#[test]
fn a_sketch_runs_the_bmp280s_forced_measurements_through_the_datasheet_formulas() {
    // The sketch resets the chip, reads the trimming values (the datasheet
    // example's: dig_T1 27504, dig_T3 −1000, dig_P1 36477, dig_P9 6000),
    // then every 200 ms starts a forced measurement at temperature ×2 and
    // pressure ×16, polls status until it is done, and prints what the
    // datasheet's own 32-bit compensation makes of the six data bytes. The
    // raw values are chosen so that comes to what the dialog says: 22.5 °C
    // and 1013.25 hPa, then −10 °C and 900 hPa. The measurement takes
    // 1 + 2·2 + 2·16 + 0.5 = 37.5 ms of simulation time, which is firmware
    // time here (1 ms a step, 16 000 cycles); the chip hears the write a step
    // after the sketch sends it, so the sketch waits 38–40 ms. Afterwards the
    // chip is back in sleep mode.
    let mut c = Circuit::with_options(OPTIONS, &with_module(BMP280_HEX, &bmp280(22.5, 1013.25)));
    assert!(c.sim.bad_connection_list.is_empty());
    let text = printed(&mut c, 300);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[..3],
        ["id 58", "ctrl 0", "cal 27504 -1000 36477 6000"],
        "{text:?}"
    );
    let first = bmp_line(lines[3]);
    assert_eq!((first.0, first.1, first.2), (2250, 101_325, 0), "{text:?}");
    assert!((38..=40).contains(&first.3), "waited {} ms", first.3);

    let i = c.elm(ElmKind::Bmp280);
    for (row, value) in [(0, -10.0), (1, 900.0)] {
        let mut ei = c.sim.elms[i].edit_info(row).expect("a row");
        ei.value = value;
        c.sim.elms[i].set_edit_value(row, &ei, &mut c.sim.st);
    }
    let text = printed(&mut c, 600);
    c.assert_clean();
    let last = text.lines().last().expect("more lines");
    let next = bmp_line(last);
    assert_eq!((next.0, next.1, next.2), (-1000, 90_000, 0), "{text:?}");
    let mut info = vec![String::new(); 10];
    c.sim.elms[i].get_info(&mut info);
    assert_eq!(info[0], "BMP280 at 0x76");
    assert!(c.dump().contains("251 400 64 528 128 0 -10 900"));
}

#[test]
fn sdo_high_moves_the_bmp280_to_0x77() {
    let body = join(&[
        with_module(BMP280_HEX, &bmp280(20.0, 1000.0)),
        wire((400, 128), (360, 128)),
        "R 360 128 320 128 0 0 40 5 0 0 0.5".to_string(),
    ]);
    let mut c = Circuit::with_options(OPTIONS, &body);
    let text = printed(&mut c, 50);
    assert!(text.starts_with("id FF"), "{text:?}");
    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Bmp280)].get_info(&mut info);
    assert_eq!(info[0], "BMP280 at 0x77");
}

const BH1750_HEX: &str = include_str!("fixtures/bh1750_uno.hex");

/// A BH1750 module at (400, 64) — GND, VCC, SDA, SCL, ADDR — seeing `lux`.
fn bh1750(lux: f64) -> String {
    format!("252 400 64 528 128 0 {lux}")
}

#[test]
fn a_sketch_drives_the_bh1750_by_opcodes() {
    // 250 lx. Continuous H at MTreg 69: 250 × 1.2 = 300 counts, ready 120 ms
    // after the command (the sketch waits the 180 ms maximum). MTreg 138
    // doubles it to 600 and the measurement time to 240 ms (the sketch
    // waits 360). One-time L at MTreg 138 sees 248 lx (4 lx steps):
    // 248 × 1.2 × 2 = 595.2 → 595, then powers down, so the reset the
    // sketch sends next is not taken and the count stays. H2 at MTreg 69:
    // 250 × 1.2 × 2 = 600.
    let mut c = Circuit::with_options(OPTIONS, &with_module(BH1750_HEX, &bh1750(250.0)));
    assert!(c.sim.bad_connection_list.is_empty());
    let text = printed(&mut c, 1000);
    c.assert_clean();
    assert_eq!(
        text.lines().collect::<Vec<_>>(),
        ["H 300", "H138 600", "L 595", "L 595", "H2 600"],
        "{text:?}"
    );
    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Bh1750)].get_info(&mut info);
    assert_eq!(info[0], "BH1750 at 0x23");
    assert_eq!(info[3], "MTreg = 69");
}

#[test]
fn addr_high_moves_the_bh1750_to_0x5c() {
    // The sketch talks to 0x23 and reads the released bus: 0xFFFF.
    let body = join(&[
        with_module(BH1750_HEX, &bh1750(250.0)),
        wire((400, 128), (360, 128)),
        "R 360 128 320 128 0 0 40 5 0 0 0.5".to_string(),
    ]);
    let mut c = Circuit::with_options(OPTIONS, &body);
    let text = printed(&mut c, 300);
    assert!(text.starts_with("H 65535"), "{text:?}");
    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Bh1750)].get_info(&mut info);
    assert_eq!(info[0], "BH1750 at 0x5c");
}

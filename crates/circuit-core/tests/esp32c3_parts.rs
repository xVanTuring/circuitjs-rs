// SPDX-License-Identifier: GPL-2.0-or-later
//! Parts that answer firmware inside a timestep ([`circuit_core::pin_device`]),
//! on the ESP32-C3 board: the same HC-SR04, DHT22, HX711 and 74HC165 the Uno
//! tests in `sensors.rs`, `hx711.rs` and `shift.rs` use, driven by
//! Arduino-ESP32 sketches.
//!
//! The fixtures are the `.ino.txt` sketches next to them, compiled by
//! arduino-cli 1.5.1 for `esp32:esp32:esp32c3` (core 3.3.11) with the default
//! board options, as in `esp32c3.rs`; `dht22` uses the Adafruit DHT sensor
//! library 1.4.7 itself. Each is the application image (`.ino.bin`).

mod harness;

use circuit_core::elm::esp32c3::Esp32c3Elm;
use circuit_core::elm::{Elm, ElmKind};
use harness::*;

const HCSR04: &[u8] = include_bytes!("fixtures/esp32c3/hcsr04.bin");
const DHT22: &[u8] = include_bytes!("fixtures/esp32c3/dht22.bin");
const HC165: &[u8] = include_bytes!("fixtures/esp32c3/hc165.bin");

/// The board line anchored at (0, 0), running `app`, `ticks` of chip time
/// (160 MHz) a timestep.
fn board(app: &[u8], ticks: i64) -> String {
    let mut e = Esp32c3Elm::new(0, 0);
    e.ticks_per_step = ticks;
    e.load_firmware_bin(app).expect("the application boots");
    e.dump()
}

/// Board posts: J1 runs down x = 0, J3 down x = 144, from y = 16.
const IO2: (i32, i32) = (0, 64);
const IO3: (i32, i32) = (0, 80);
const IO4: (i32, i32) = (144, 176);
const IO5: (i32, i32) = (144, 160);
const IO6: (i32, i32) = (144, 144);
const IO7: (i32, i32) = (144, 128);

fn net_left(p: (i32, i32), name: &str) -> String {
    format!("207 {} {} {} {} 0 {name}", p.0, p.1, p.0 - 16, p.1)
}

fn net_right(p: (i32, i32), name: &str) -> String {
    format!("207 {} {} {} {} 0 {name}", p.0, p.1, p.0 + 16, p.1)
}

/// Run until the board has printed `lines` whole lines, or `limit` steps.
fn serial_lines(c: &mut Circuit, lines: usize, limit: u32) -> Vec<String> {
    let b = c.elm(ElmKind::Esp32c3DevKit);
    let mut text = String::new();
    for _ in 0..limit {
        c.run(1);
        let out = c.sim.elms[b]
            .take_serial()
            .expect("the board has a console");
        text.push_str(&String::from_utf8(out).unwrap());
        // `println` ends a line with "\r\n", `printf("…\n")` with "\n".
        if text.matches('\n').count() >= lines {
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

// ---------------------------------------------------------------------------
// HC-SR04
// ---------------------------------------------------------------------------

/// The board and an HC-SR04 at (-200, 32) — VCC, TRIG, ECHO, GND down its
/// left edge — set to `cm`: TRIG from IO3, ECHO to IO2, on labelled nets.
fn board_and_sonar(ticks: i64, cm: f64, sonar_first: bool) -> String {
    let mut parts = vec![board(HCSR04, ticks), format!("228 -200 32 -56 80 0 {cm}")];
    if sonar_first {
        parts.reverse();
    }
    parts.extend([
        net_left(IO2, "ECHO"),
        net_left(IO3, "TRIG"),
        net_left((-200, 48), "TRIG"),
        net_left((-200, 64), "ECHO"),
        "R -200 32 -248 32 0 0 40 5 0 0 0.5".to_string(),
        gnd((-200, 80)),
    ]);
    join(&parts)
}

#[test]
fn pulsein_on_the_esp32_times_the_echo_inside_one_timestep() {
    // 100 cm is a 5.8 ms echo. At 1.6 M ticks a step (10 ms) the trigger and
    // the whole echo are inside one step; at 80 000 (0.5 ms) they span a
    // dozen. The sonar is listed before or after the board.
    for (ticks, sonar_first) in [(1_600_000, false), (1_600_000, true), (80_000, false)] {
        let what = format!("{ticks} ticks a step, sonar first: {sonar_first}");
        let mut c = Circuit::new(&board_and_sonar(ticks, 100.0, sonar_first));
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
            // so it comes out up to a microsecond short: 5799 or 5800.
            assert!((5798..=5800).contains(&us), "{what}: {us} µs");
            assert_eq!(cm, us / 58, "{what}: {l}");
        }
        assert_eq!(info(&c, ElmKind::Hcsr04)[2], "echo = 5.80 ms", "{what}");
    }
}

// ---------------------------------------------------------------------------
// DHT22
// ---------------------------------------------------------------------------

/// The board and a DHT22 at (-200, 32) — VCC, SDA, NC, GND down its left
/// edge — at `celsius` and `rh`, SDA to IO4 over a labelled net.
fn board_and_dht(ticks: i64, celsius: f64, rh: f64, dht_first: bool) -> String {
    let mut parts = vec![
        board(DHT22, ticks),
        format!("230 -200 32 -104 80 0 {celsius} {rh}"),
    ];
    if dht_first {
        parts.reverse();
    }
    parts.extend([
        net_right(IO4, "DATA"),
        net_left((-200, 48), "DATA"),
        "R -200 32 -248 32 0 0 40 3.3 0 0 0.5".to_string(),
        gnd((-200, 80)),
    ]);
    join(&parts)
}

#[test]
fn the_dht_library_reads_the_sensor_on_the_esp32() {
    // The library's read is about 5 ms of bit timing, inside one 10 ms step
    // or across ten 0.5 ms ones; it reads at most every 2 s, so two lines
    // are two real exchanges.
    for (ticks, dht_first) in [(1_600_000, false), (1_600_000, true), (80_000, false)] {
        let what = format!("{ticks} ticks a step, sensor first: {dht_first}");
        let mut c = Circuit::new(&board_and_dht(ticks, -12.5, 61.0, dht_first));
        let limit = (5 * 160_000_000 / ticks) as u32;
        let lines = serial_lines(&mut c, 2, limit);
        c.assert_clean();
        assert_eq!(lines, ["-12.5 61.0", "-12.5 61.0"], "{what}");
        assert_eq!(info(&c, ElmKind::Dht22)[3], "replies = 2", "{what}");
    }
}

// ---------------------------------------------------------------------------
// HX711
// ---------------------------------------------------------------------------

const HX711: &[u8] = include_bytes!("fixtures/esp32c3/hx711.bin");

#[test]
fn an_hx711_read_the_bogde_way_on_the_esp32() {
    // An HX711 at (-300, 32) — VCC, DT, SCK, GND — with DT on IO2 and SCK
    // on IO3, 1000 g on its cell at 420 counts a gram over 8000: 428 000
    // counts at A128, 214 000 at A64. The sketch clocks with the library's
    // shiftInSlow; 3.3 V supply.
    for ticks in [1_600_000, 80_000] {
        let body = join(&[
            board(HX711, ticks),
            "248 -300 32 -76 80 0 1000 420 8000".to_string(),
            net_left(IO2, "DT"),
            net_left(IO3, "SCK"),
            net_left((-300, 48), "DT"),
            net_left((-300, 64), "SCK"),
            "R -300 32 -348 32 0 0 40 3.3 0 0 0.5".to_string(),
            gnd((-300, 80)),
        ]);
        let mut c = Circuit::new(&body);
        let limit = (2 * 160_000_000 / ticks) as u32;
        let lines = serial_lines(&mut c, 4, limit);
        c.assert_clean();
        assert_eq!(
            lines,
            ["A128 428000", "A64 214000", "428000", "428000"],
            "{ticks} ticks a step"
        );
    }
}

// ---------------------------------------------------------------------------
// 74HC165
// ---------------------------------------------------------------------------

/// The nets that give a chip at `(x, top)` the parallel inputs of `byte`
/// (D0..D7 down its left edge) from nets HI and LO.
fn parallel_inputs(x: i32, top: i32, byte: u8) -> Vec<String> {
    (0..8)
        .map(|i| {
            let level = if byte & (1 << i) != 0 { "HI" } else { "LO" };
            net_left((x, top + 16 * i), level)
        })
        .collect()
}

/// The board and two 74HC165s in a chain, as `shift.rs` wires them to the
/// Uno: the near chip's Q7 to IO6, the far chip's Q7 into the near chip's
/// DS, PL (IO5) and CP (IO7) shared. The near chip reads 0xA5, the far one
/// 0x3C; the chips run from 3.3 V.
fn hc165_chain(order: [usize; 3]) -> String {
    hc165_chain_on(HC165, [IO5, IO6, IO7], order)
}

/// `hc165_chain` with `app` on the board and LOAD, DATA and CLOCK on the
/// three pins `pins` names.
fn hc165_chain_on(app: &[u8], pins: [(i32, i32); 3], order: [usize; 3]) -> String {
    let lines = [
        board(app, 1_600_000),
        "229 -400 0 -304 112 0".to_string(),
        "229 -400 200 -304 312 0".to_string(),
    ];
    let mut parts: Vec<String> = order.iter().map(|&i| lines[i].clone()).collect();
    parts.extend([
        net_right(pins[0], "LOAD"),
        net_right(pins[1], "DATA"),
        net_right(pins[2], "CLOCK"),
    ]);
    for (top, ds, q7, byte) in [(0, "CHAIN", "DATA", 0xA5), (200, "LO", "CHAIN", 0x3C)] {
        parts.extend(parallel_inputs(-400, top, byte));
        parts.extend([
            net_right((-304, top), "LOAD"),
            net_right((-304, top + 16), "CLOCK"),
            net_right((-304, top + 32), "LO"),
            net_right((-304, top + 48), ds),
            net_right((-304, top + 64), q7),
            net_right((-304, top + 96), "HI"),
            net_right((-304, top + 112), "LO"),
        ]);
    }
    parts.extend([
        "R 400 400 440 400 0 0 40 3.3 0 0 0.5".to_string(),
        net_left((400, 400), "HI"),
        gnd((400, 440)),
        net_left((400, 440), "LO"),
    ]);
    join(&parts)
}

#[test]
fn shiftin_and_digitalread_on_the_esp32_read_a_chain_of_two_165s() {
    // All sixteen bits are clocked inside one step: each read has to see the
    // bit the last clock edge moved into Q7.
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2]] {
        let mut c = Circuit::new(&hc165_chain(order));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{order:?}: {:?}",
            c.sim.bad_connection_list
        );
        let lines = serial_lines(&mut c, 3, 100);
        c.assert_clean();
        assert_eq!(lines.len(), 3, "{order:?}: {lines:?}");
        assert!(lines.iter().all(|l| l == "A53C"), "{order:?}: {lines:?}");
    }
}

// ---------------------------------------------------------------------------
// SPI (GPSPI2)
// ---------------------------------------------------------------------------

/// `spi.ino.txt`: `SPI.begin()` on the default pins — SCK IO4, MISO IO5,
/// MOSI IO6 — at 1 MHz, mode 0; IO7 pulsed low before each exchange; then
/// `transfer(0xA5)` and `transfer16(0x1234)`, printed as "AA BBBB".
const SPI: &[u8] = include_bytes!("fixtures/esp32c3/spi.bin");

#[test]
fn spi_with_mosi_jumpered_to_miso_reads_back_what_it_sent() {
    // A wire from MOSI (IO6) to MISO (IO5): each bit is on the wire half a
    // period before the edge that samples it.
    let body = join(&[
        board(SPI, 1_600_000),
        wire(IO6, (176, 144)),
        wire((176, 144), (176, 160)),
        wire((176, 160), IO5),
    ]);
    let mut c = Circuit::new(&body);
    let lines = serial_lines(&mut c, 3, 100);
    c.assert_clean();
    assert_eq!(lines, ["A5 1234", "A5 1234", "A5 1234"]);
}

#[test]
fn spi_with_miso_open_reads_zeros() {
    let mut c = Circuit::new(&board(SPI, 1_600_000));
    let lines = serial_lines(&mut c, 2, 100);
    assert_eq!(lines, ["00 0000", "00 0000"]);
}

#[test]
fn spi_reads_a_chain_of_two_165s() {
    // PL on IO7, Q7 on MISO, CP on SCK. Mode 0 samples on the rising edge,
    // before the edge shifts the next bit in: the near chip's D7 first.
    // After eight bits the far chip's byte has moved in behind, and then the
    // far chip's DS (LO) fills the rest.
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2]] {
        let mut c = Circuit::new(&hc165_chain_on(SPI, [IO7, IO5, IO4], order));
        assert!(c.sim.bad_connection_list.is_empty());
        let lines = serial_lines(&mut c, 3, 100);
        c.assert_clean();
        assert!(lines.iter().all(|l| l == "A5 3C00"), "{order:?}: {lines:?}");
    }
}

/// The board and two 74HC595s in a chain from 3.3 V: DS of the near one on
/// MOSI, its Q7S into the far one's DS, SHCP on SCK and STCP on IO7, with a
/// 10 kΩ load on every output.
fn hc595_chain() -> String {
    let mut parts = vec![
        board(SPI, 1_600_000),
        "222 -400 0 -304 128 0".to_string(),
        "222 -400 200 -304 328 0".to_string(),
        net_right(IO6, "DATA"),
        net_right(IO4, "CLOCK"),
        net_right(IO7, "LATCH"),
        "R 400 400 440 400 0 0 40 3.3 0 0 0.5".to_string(),
        net_left((400, 400), "VCC"),
        gnd((400, 440)),
        net_left((400, 440), "GND"),
        net_right((-304, 128), "CHAIN"),
    ];
    for (top, ds) in [(0, "DATA"), (200, "CHAIN")] {
        parts.extend([
            net_left((-400, top), ds),
            net_left((-400, top + 16), "CLOCK"),
            net_left((-400, top + 32), "LATCH"),
            net_left((-400, top + 48), "VCC"),
            net_left((-400, top + 64), "GND"),
            net_left((-400, top + 80), "VCC"),
            net_left((-400, top + 96), "GND"),
        ]);
        for i in 0..8 {
            let y = top + 16 * i;
            parts.push(res((-304, y), (-256, y), 10_000.0));
            parts.push(gnd((-256, y)));
        }
    }
    join(&parts)
}

fn chip_byte(c: &Circuit, top: i32) -> u8 {
    (0..8).fold(0, |acc, i| {
        acc | (u8::from(c.v(-304, top + 16 * i) > 1.65) << i)
    })
}

#[test]
fn spi_fills_a_chain_of_two_595s_that_a_latch_pulse_shows() {
    // 0xA5, 0x12, 0x34 go out: the last two bytes stay in the chain, 0x34 in
    // the near chip and 0x12 in the far one, and the next loop's rising edge
    // on IO7 latches them to the outputs.
    let mut c = Circuit::new(&hc595_chain());
    assert!(
        c.sim.bad_connection_list.is_empty(),
        "{:?}",
        c.sim.bad_connection_list
    );
    serial_lines(&mut c, 2, 100);
    c.run(2);
    c.assert_clean();
    assert_eq!(chip_byte(&c, 0), 0x34);
    assert_eq!(chip_byte(&c, 200), 0x12);
}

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
use circuit_core::rp2040::{PadDrive, Rp2040};
use harness::*;

/// `fixtures/rp2040/blink.ino.txt`: GP25 and GP15 toggle every 100 ms.
const BLINK: &[u8] = include_bytes!("fixtures/rp2040/blink.uf2");
/// `fixtures/rp2040/serial.ino.txt`: Serial1 greeting, float results, the
/// uptime every 100 ms, an echo.
const SERIAL: &[u8] = include_bytes!("fixtures/rp2040/serial.bin");
/// `fixtures/rp2040/io.ino.txt`: an edge-counting interrupt on GP14, GP13
/// with its pull-down, the ADC on GP26 and the temperature sensor, and
/// analogWrite(64) on GP15; a report every 50 ms.
const IO: &[u8] = include_bytes!("fixtures/rp2040/io.bin");

fn chip(file: &[u8]) -> Rp2040 {
    let mut chip = Rp2040::new();
    chip.load_flash(file).expect("the firmware boots");
    chip
}

/// Run the chip until `ms` of firmware time, returning the console text.
fn console_until(chip: &mut Rp2040, ms: u64) -> String {
    let mut out = Vec::new();
    while chip.bus.micros() < ms * 1000 {
        chip.run(200_000);
        out.extend(chip.take_console());
        assert_eq!(chip.halt(), None);
    }
    String::from_utf8(out).expect("text")
}

#[test]
fn the_serial_sketch_prints_float_results_and_its_uptime_on_uart0() {
    let mut c = chip(SERIAL);
    let text = console_until(&mut c, 150);
    // Hand-computed: √2 = 1.41421356, sin 2 = 0.90929743, e² = 7.38905610,
    // ln 2 = 0.69314718 (six places); √0.5 = 0.707106781187, sin 0.5 =
    // 0.479425538604, atan2(1, -0.5) = π - atan 2 = 2.034443935796 (twelve);
    // 1000003 = 7 × 142857 + 4. println ends lines with CR LF, printf's
    // "\n" is a bare LF.
    assert_eq!(
        text,
        "hello from pico\r\n\
         sqrtf=1.414214 sinf=0.909297 expf=7.389056 logf=0.693147\n\
         sqrt=0.707106781187 sin=0.479425538604 atan2=2.034443935796\n\
         div=142857 mod=4\n\
         100\r\n"
    );
    // Typed input arrives through the receive interrupt and is echoed.
    c.console_input(b"ab");
    let text = console_until(&mut c, 320);
    assert_eq!(text, "echo=a\r\necho=b\r\n200\r\n300\r\n");
}

#[test]
fn millis_agrees_with_the_chip_clock() {
    let mut c = chip(SERIAL);
    let mut out = String::new();
    while !out.ends_with("300\r\n") {
        c.run(20_000);
        out.push_str(&String::from_utf8(c.take_console()).unwrap());
        assert!(c.bus.micros() < 400_000, "{out:?}");
    }
    // The sketch prints millis() the moment it reaches 300; five bytes at
    // 115200 baud (86.8 µs each) later the last one has left the UART.
    let us = c.bus.micros();
    assert!((300_000..300_000 + 1_000).contains(&us), "{us} µs");
}

#[test]
fn the_io_sketch_counts_edges_reads_pins_and_the_adc() {
    let mut c = chip(IO);
    c.set_adc_volts([1.0, 0.0, 0.0, 0.0]);
    let text = console_until(&mut c, 20);
    // round(1.0 V / 3.3 V × 4096) = 1241; the sensor's 0.706 V is 876
    // counts, which analogReadTemp turns back into 27.14 °C.
    assert_eq!(text, "edges=0 gp13=0 a0=1241 temp=27.1\n");
    // Three falling edges on GP14 (pulled up), and GP13 driven high.
    let high = 1 << 14 | 1 << 13;
    c.set_pad_levels(high);
    for _ in 0..3 {
        c.run(20_000);
        c.set_pad_levels(1 << 13);
        c.run(20_000);
        c.set_pad_levels(high);
    }
    let text = console_until(&mut c, 70);
    assert_eq!(text, "edges=3 gp13=1 a0=1241 temp=27.1\n");
}

#[test]
fn analog_write_is_hardware_pwm_at_1_khz() {
    let mut c = chip(IO);
    console_until(&mut c, 30);
    let hz = c.clk_sys_hz();
    let edges: Vec<(u64, bool)> = c
        .take_pad_changes()
        .iter()
        .filter(|ch| ch.pad == 15)
        .map(|ch| (ch.tick, ch.drive == PadDrive::High))
        .collect();
    // analogWrite's defaults are 1 kHz and range 255. arduino-pico keeps
    // the divider at or under 255 by doubling the scale: 200 MHz /
    // (255 × 1000) = 784 is too big, 510 gives 392, 1020 gives 196.08. So TOP
    // is 1019, and the divider 196.078 × 16 = 3137 sixteenths = 196 + 1/16
    // (DIV 0xC41). A period is 1020 × 196.0625 = 199 983.75 cycles; the level
    // is 64 << 3 >> 1 = 256 counts, high for 256 × 196.0625 = 50 192 cycles.
    // Pin changes are stamped in nanoseconds: 5 per cycle at 200 MHz.
    let div = c.bus.pwm.read(7 * 0x14 + 4, 0).unwrap();
    let top = c.bus.pwm.read(7 * 0x14 + 0x10, 0).unwrap();
    assert_eq!((div, top), (0xC41, 1019));
    let rises: Vec<u64> = edges.iter().filter(|e| e.1).map(|e| e.0).collect();
    let falls: Vec<u64> = edges.iter().filter(|e| !e.1).map(|e| e.0).collect();
    assert!(rises.len() > 20, "{edges:?}");
    let period = rises[20] - rises[10];
    assert!(
        (9_999_185..=9_999_190).contains(&period),
        "ten periods: {period} ns"
    );
    let high = falls.iter().find(|&&f| f > rises[10]).unwrap() - rises[10];
    assert!((250_955..=250_965).contains(&high), "high for {high} ns");
    assert_eq!(hz, 200_000_000);
}

#[test]
fn the_board_hands_uart0_to_the_host_console() {
    let mut c = Circuit::new(&board_line(SERIAL));
    let b = c.elm(ElmKind::RaspberryPiPico);
    // 120 ms of firmware.
    c.run(240);
    let out = c.sim.elms[b]
        .take_serial()
        .expect("the board has a console");
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.starts_with("hello from pico\r\nsqrtf=1.414214"),
        "{text:?}"
    );
    assert!(text.ends_with("100\r\n"), "{text:?}");
    c.sim.elms[b].serial_input(b"z");
    c.run(20);
    let text = String::from_utf8(c.sim.elms[b].take_serial().unwrap()).unwrap();
    assert_eq!(text, "echo=z\r\n");
}

#[test]
fn the_board_reads_a_divider_on_gp26() {
    // GP26 is pin 31, the right column's tenth post: (160, 16 + 9 × 16).
    // Two 10 kΩ resistors split a 3.3 V source; GP26's pad is released
    // once the sketch hands it to the ADC, so the divider reads 1.65 V.
    let body = join(&[
        board_line(IO),
        vsrc((288, 240), (288, 112), 3.3),
        gnd((288, 240)),
        res((288, 112), (224, 112), 10_000.0),
        wire((224, 112), (224, 160)),
        wire((224, 160), (160, 160)),
        res((224, 160), (224, 240), 10_000.0),
        gnd((224, 240)),
    ]);
    let mut c = Circuit::new(&body);
    c.run(120);
    c.assert_clean();
    let b = c.elm(ElmKind::RaspberryPiPico);
    let out = String::from_utf8(c.sim.elms[b].take_serial().unwrap()).unwrap();
    let last = out.lines().last().unwrap_or_default().to_string();
    // 1.65 V is 2048 counts; the pad's pull-down, until adc_gpio_init
    // releases it, is gone by the second report.
    assert_eq!(last, "edges=0 gp13=0 a0=2048 temp=27.1", "{out:?}");
}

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

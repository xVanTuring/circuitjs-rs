// SPDX-License-Identifier: GPL-2.0-or-later
//! End-to-end behaviour tests for the Arduino Uno element.
//!
//! The firmware blobs are real Intel HEX produced by the avr-gcc toolchain
//! (assembling the tiny programs below), so these tests cover the whole
//! chain: HEX parsing → flash loading → instruction execution → GPIO driving
//! and sensing → the analog solver around it. Expected times are counted by
//! hand from the ATmega328P cycle table and spelled out in comments.

mod harness;

use circuit_core::avr;
use circuit_core::elm::{arduino::ArduinoElm, registry, Elm, ElmKind};

use harness::*;

// `blink.S`: init (4 cyc) then a 754-cycle loop: out/ldi = 2, the 250-iter
// `dec`/`brne` inner = 250 + 249*2 + 1 = 749, `eor` = 1, `rjmp` = 2.
const BLINK_HEX: &str = ":1000000030E220E22AB92BB92BB91AEF1A95F1F791\n\
                         :040010002327FACFD9\n\
                         :00000001FF\n";

// `blink.ino` from the Arduino core itself, compiled by arduino-cli
// (`arduino:avr:uno` 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7): pinMode(13,
// OUTPUT) in setup, then digitalWrite/delay(500) in loop. 924 bytes of
// program, so this exercises the Timer0 overflow interrupt, `micros()`'s
// TCNT0/TIFR0 reads and the whole interrupt frame, not just GPIO.
const BLINK_UNO_HEX: &str = include_str!("fixtures/blink_uno.hex");

// `follow.S`: one iteration = in 1 + andi 1 + 5×add 5 + out 1 + rjmp 2 = 11.
const FOLLOW_HEX: &str = ":1000000010E21AB906B10170000F000F000F000FC7\n\
                          :06001000000F0BB9F7CF51\n\
                          :00000001FF\n";

/// The Uno element line anchored at (0, 0) with `cycles_per_step` = 80 —
/// 16 MHz against the default 5 µs maximum timestep.
fn uno_line(hex: &str) -> String {
    let img = avr::parse_hex(hex).expect("hex firmware parses");
    format!(
        "217 0 0 176 240 0 80 {} {}",
        img.start,
        avr::b64_encode(&img.bytes)
    )
}

/// The D5 header post (left column, sixth pin) sits at (0, 96) for an
/// anchor of (0, 0); the load resistor carries it to (32, 96), a wire on to
/// (64, 96) where the ground sits.
const D5_LOAD: &str = "\
r 0 96 32 96 0 10000
w 32 96 64 96 0
g 64 96 64 80 0
";

#[test]
fn empty_board_is_inert_and_stays_silent() {
    let mut c = Circuit::new("217 0 0 176 240 0 80 0 -\n");
    c.run(20);
    c.assert_clean();
    let i = c.elm(ElmKind::ArduinoUno);
    assert!(c.sim.elms[i].firmware_info().is_none());
    // D5 is an input with no pull-up and nothing attached: it sits at 0.
    assert_close(c.v(0, 96), 0.0, 1e-9, "floating input reads zero");
}

#[test]
fn blink_firmware_toggles_d5_at_the_counted_interval() {
    let body = format!("{}\n{D5_LOAD}", uno_line(BLINK_HEX));
    let mut c = Circuit::new(&body);
    c.run(3); // ≈ 240 cycles: init + first out, far short of the first eor
    c.assert_clean();
    assert_close(c.v(0, 96), 5.0, 1e-3, "D5 high after the init out");
    // The 10 kΩ load carries I = 5 V / (10 kΩ + the 1 Ω drive resistance)
    // = 4.9995e-4 A while the pin is driven.
    let r = c.elm(ElmKind::Resistor);
    assert_close(
        c.current(r).abs(),
        5.0 / 10001.0,
        1e-9,
        "load current at 5 V",
    );

    c.run(9); // step 12: ≥ 960 cycles > the first toggle at ≈ 756
    c.assert_clean();
    assert_close(c.v(0, 96), 0.0, 1e-3, "D5 low after the first eor");
    assert_close(c.current(r).abs(), 0.0, 1e-9, "no current at 0 V");

    c.run(12); // step 24: ≥ 1920 cycles > the second toggle at ≈ 1510
    c.assert_clean();
    assert_close(c.v(0, 96), 5.0, 1e-3, "D5 high again");
}

#[test]
fn firmware_survives_the_save_reload_round_trip() {
    let body = format!("{}\n{D5_LOAD}", uno_line(BLINK_HEX));
    let mut c = Circuit::new(&body);
    c.run(3);
    assert_close(c.v(0, 96), 5.0, 1e-3, "high before the reload");

    let text = c.dump();
    assert_eq!(
        text,
        Circuit::from_text(&text).dump(),
        "dump is a fixed point"
    );
    c.reload();
    c.run(3); // the reloaded board re-runs the same 4-cycle init
    c.assert_clean();
    assert_close(c.v(0, 96), 5.0, 1e-3, "still high after the reload");
}

#[test]
fn firmware_can_be_uploaded_through_the_core_api() {
    // The class-name path used by the element menus.
    let elm =
        registry::construct_element("ArduinoUnoElm", 0, 0).expect("the class name is registered");
    assert_eq!(elm.kind(), ElmKind::ArduinoUno);

    // The trait hook a host (wasm) would call for "upload sketch". The
    // follow program carries 16 + 6 payload bytes ending at 0x16.
    let mut e = ArduinoElm::new(0, 0);
    assert!(!e.firmware_loaded());
    e.load_firmware_hex(FOLLOW_HEX).expect("the HEX loads");
    assert_eq!(e.image.len(), 22);
    assert!(e.firmware_info().unwrap().contains("22 bytes"));

    // A bad checksum is rejected and leaves the previous firmware alone.
    assert!(e.load_firmware_hex(":020000000C9470\n").is_err());
    assert_eq!(
        e.image.len(),
        22,
        "a rejected upload must not clear the board"
    );
}

#[test]
fn an_input_pin_drives_an_output_pin() {
    // A 3.3 V source behind a 1 kΩ resistor into A0 (right column, row 1);
    // the firmware mirrors A0 onto D5 each 11-cycle iteration.
    let high = format!(
        "{}\nv 112 32 144 32 0 0 40 3.3 0 0 0.5\ng 112 32 112 48 0\nr 144 32 176 32 0 1000\n{D5_LOAD}",
        uno_line(FOLLOW_HEX)
    );
    let mut c = Circuit::new(&high);
    c.run(3); // step 2 already mirrors: one iteration fits inside 80 cycles
    c.assert_clean();
    assert_close(c.v(0, 96), 5.0, 1e-3, "A0 = 3.3 V mirrors onto D5 high");

    let low = high.replace("40 3.3 ", "40 0 ");
    let mut c = Circuit::new(&low);
    c.run(6);
    c.assert_clean();
    assert_close(c.v(0, 96), 0.0, 1e-9, "A0 = 0 V mirrors onto D5 low");
}

#[test]
fn a_pin_above_the_logic_threshold_reads_high() {
    // 2.6 V clears the simulator's 2.5 V logic threshold, 2.4 V does not.
    // The divider is unloaded (the pin draws no DC current), so the node
    // sits exactly on the source: the resistor is there to prove the
    // threshold is on the node voltage, not the source.
    for (volts, level) in [(2.6, 5.0), (2.4, 0.0)] {
        let body = format!(
            "{}\nv 112 32 144 32 0 0 40 {volts} 0 0 0.5\ng 112 32 112 48 0\nr 144 32 176 32 0 1000\n{D5_LOAD}",
            uno_line(FOLLOW_HEX)
        );
        let mut c = Circuit::new(&body);
        c.run(4);
        c.assert_clean();
        assert_close(
            c.v(0, 96),
            level,
            1e-3,
            "{volts} V on A0 -> D5 at {level} V",
        );
    }
}

/// The Uno element line with an explicit instruction budget per timestep.
fn uno_line_with(hex: &str, cycles_per_step: i64) -> String {
    let img = avr::parse_hex(hex).expect("hex firmware parses");
    format!(
        "217 0 0 176 240 0 {cycles_per_step} {} {}",
        img.start,
        avr::b64_encode(&img.bytes)
    )
}

/// D13 (the Uno's built-in LED) is post 13: left column, row 13, at
/// (0, 224) for an anchor of (0, 0).
const D13_LOAD: &str = "\
r 0 224 32 224 0 10000
w 32 224 64 224 0
g 64 224 64 208 0
";

#[test]
fn real_blink_sketch_toggles_pin_13_at_half_second_intervals() {
    // 65536 cycles per timestep is 4.096 ms of firmware time (16 MHz), so
    // `delay(500)` — 500 ms, 8_000_000 cycles — is 8e6 / 65536 = 122.07
    // timesteps. Every half period must therefore land on step 122 or 123,
    // and the two half periods must be equal within a step.
    const CYCLES: i64 = 65536;
    let body = format!("{}\n{D13_LOAD}", uno_line_with(BLINK_UNO_HEX, CYCLES));
    let mut c = Circuit::new(&body);

    let mut level = c.v(0, 224) > 2.5; // setup() leaves the pin low
    assert!(!level, "D13 starts low");
    let mut flips: Vec<u32> = Vec::new();
    for step in 1..=400u32 {
        c.run(1);
        let now = c.v(0, 224) > 2.5;
        if now != level {
            flips.push(step);
            level = now;
        }
    }
    c.assert_clean();
    // `loop()` writes HIGH before its first delay, so the first flip is that
    // write, not a delay boundary; the intervals after it are the delays.
    assert!(flips.len() >= 3, "expected several toggles, saw {flips:?}");
    let delays: Vec<u32> = flips.windows(2).skip(1).map(|w| w[1] - w[0]).collect();
    for (i, steps) in delays.iter().enumerate() {
        assert!(
            (121..=123).contains(steps),
            "delay(500) #{i} took {steps} steps, expected 122 +/- 1 (flips {flips:?})"
        );
    }
    // Both halves of the cycle are `delay(500)`, so they must match.
    assert!(
        delays.windows(2).all(|w| w[0].abs_diff(w[1]) <= 1),
        "half periods are not symmetric: {delays:?}"
    );
}

/// `adc.ino` compiled by the same toolchain: `setup()` makes D8..D13
/// outputs, `loop()` writes the low six bits of `analogRead(A0)` onto port B.
/// Reading those six pins back reconstructs the conversion result, so an
/// off-by-one anywhere in the ADC shows up as a wrong bit pattern.
const ADC_UNO_HEX: &str = include_str!("fixtures/adc_uno.hex");

/// A 10 kΩ load to ground on each of D8..D13 (posts 8..13, left column rows
/// 8..13) so every port B bit can be read as a node voltage.
fn port_b_loads() -> String {
    let mut s = String::new();
    for row in 8..=13 {
        let y = 16 + row * 16;
        s.push_str(&format!(
            "r 0 {y} 32 {y} 0 10000\nw 32 {y} 64 {y} 0\ng 64 {y} 64 {} 0\n",
            y - 16
        ));
    }
    s
}

/// Read D8..D13 back as the low six bits of port B.
fn read_port_b(c: &Circuit) -> u16 {
    let mut bits = 0u16;
    for row in 8..=13u32 {
        if c.v(0, (16 + row * 16) as i32) > 2.5 {
            bits |= 1 << (row - 8);
        }
    }
    bits
}

#[test]
fn a_real_sketch_reads_the_analog_pin_onto_the_port() {
    // `analogRead` selects AVcc and ADPS = 7 (/128), so a conversion takes
    // 13 * 128 = 1664 cycles — about 21 timesteps at the default 80 cycles.
    // A0 is post 15 at (176, 32), fed through 1 kΩ.
    //
    // 3.3 V samples as 3.3 * 1e8/(1e8 + 1e3) = 3.299967 V (the released pin
    // is a 1e8 resistor to ground), so code = floor(3.299967 / 5 * 1024) =
    // 675 = 0b1010100011; the low six bits are 0b100011 = 35.
    // 5 V samples as 4.99995 V -> floor(1023.99) = 1023 -> low six all ones.
    for (volts, expected) in [(3.3, 35u16), (5.0, 63)] {
        let body = format!(
            "{}\nv 112 32 144 32 0 0 40 {volts} 0 0 0.5\ng 112 32 112 48 0\nr 144 32 176 32 0 1000\n{}",
            uno_line(ADC_UNO_HEX),
            port_b_loads()
        );
        let mut c = Circuit::new(&body);
        c.run(60); // several conversions: 60 steps * 80 cycles = 4800 cycles
        c.assert_clean();
        assert_eq!(
            read_port_b(&c),
            expected,
            "A0 = {volts} V should put 0b{expected:06b} on D8..D13"
        );
    }
}

/// `intr.ino` compiled by the same toolchain: `setup()` makes D2 an output,
/// attaches a rising-edge interrupt to it, then drives exactly seven 1 ms
/// pulses; `loop()` copies the count onto D8..D13. 1 ms dwarfs the 5 µs
/// timestep, so no edge is lost to sampling.
const INTERRUPTS_UNO_HEX: &str = include_str!("fixtures/interrupts_uno.hex");

#[test]
fn a_real_sketch_counts_external_interrupts() {
    // Each pulse is digitalWrite + delay(1) = 16_000 cycles, so setup takes
    // 7 * 2 * 16_000 = 224_000 cycles ≈ 2800 timesteps at the default 80.
    // Exactly seven rising edges must be counted: an interrupt that fired
    // twice per edge would show 14 and one that missed an edge would show 6.
    let body = format!("{}\n{}", uno_line(INTERRUPTS_UNO_HEX), port_b_loads());
    let mut c = Circuit::new(&body);
    c.run(4000); // 320_000 cycles: setup finishes with room to spare
    c.assert_clean();
    assert_eq!(
        read_port_b(&c),
        7,
        "seven rising edges on D2 must be counted exactly once each"
    );
}

/// `ee.ino` compiled by the same toolchain: it reads EEPROM byte 0 (a
/// factory-fresh part reads 0xFF), turns that into 1, writes it back, and
/// reads it again — the read-back has to wait out the 3.4 ms write before it
/// can see the new byte. The result goes onto D8..D13.
const EEPROM_UNO_HEX: &str = include_str!("fixtures/eeprom_uno.hex");

#[test]
fn a_real_sketch_writes_and_reads_back_the_eeprom() {
    // A 0xFF cell becomes 1, so the low six bits must read 0b000001. If the
    // write never landed, the read-back would still be 0xFF -> 0b111111.
    let body = format!("{}\n{}", uno_line(EEPROM_UNO_HEX), port_b_loads());
    let mut c = Circuit::new(&body);
    c.run(1200); // the write is 3.4 ms: 54_400 cycles ≈ 680 timesteps
    c.assert_clean();
    assert_eq!(read_port_b(&c), 1, "the written byte must be readable back");
    c.run(200);
    assert_eq!(read_port_b(&c), 1, "and stay put");
}

/// `ser.ino` compiled by the same toolchain: `setup()` greets the console
/// over 9600 baud serial, `loop()` echoes whatever arrives. This is the
/// whole Arduino `HardwareSerial` path — its transmit ring buffer, the
/// UDRE interrupt that drains it, and the receive interrupt that fills it.
const SERIAL_UNO_HEX: &str = include_str!("fixtures/serial_uno.hex");

#[test]
fn a_real_sketch_prints_and_echoes_over_serial() {
    let mut c = Circuit::new(&uno_line(SERIAL_UNO_HEX));
    let i = c.elm(ElmKind::ArduinoUno);

    // `Serial.begin(9600)` on a 16 MHz Uno picks double speed with UBRR =
    // (F_CPU / 4 / baud - 1) / 2 = 207, so a bit is 8 * 208 = 1664 cycles and
    // a 10-bit frame is 16_640: the seventeen bytes of "Hello, circuit!\r\n"
    // take 282_880 cycles, about 3536 timesteps at the default 80 cycles each.
    c.run(4500);
    c.assert_clean();
    let banner = c.sim.elms[i].take_serial().expect("the Uno has a console");
    assert_eq!(String::from_utf8(banner).unwrap(), "Hello, circuit!\r\n");

    // Draining is what a console front-end does; it must not lose the echo.
    c.run(200);
    assert!(
        c.sim.elms[i].take_serial().unwrap().is_empty(),
        "nothing new yet"
    );

    c.sim.elms[i].serial_input(b"hi");
    c.run(1000); // two echo frames are 33_280 cycles: 416 timesteps
    c.assert_clean();
    let echo = c.sim.elms[i].take_serial().unwrap();
    assert_eq!(
        String::from_utf8(echo).unwrap(),
        "hi",
        "the sketch echoed its input"
    );
}

/// `capture.ino` compiled by the same toolchain: `setup()` arms Timer1's
/// input capture on ICP1 (D8, rising edge, no prescaler), drives two pulses
/// 1 ms wide and 2 ms apart out of D5, and prints how many edges were
/// captured and how many cycles apart the two were. The circuit has to
/// jumper D5 to D8.
const CAPTURE_UNO_HEX: &str = include_str!("fixtures/capture_uno.hex");

#[test]
fn a_real_sketch_times_its_own_pulses_through_input_capture() {
    // D5 is post 5 at (0, 96) and D8 is post 8 at (0, 144); the wire between
    // them is the jumper the sketch expects.
    let body = format!("{}\nw 0 96 0 144 0", uno_line(CAPTURE_UNO_HEX));
    let mut c = Circuit::new(&body);
    let i = c.elm(ElmKind::ArduinoUno);

    // The sketch drives HIGH, waits, LOW, waits, HIGH: two rising edges two
    // delay(1)s — 32_000 cycles — apart. The pulses are 1 ms wide against a
    // 5 µs timestep, so no edge is lost to pin sampling, and the two falling
    // edges in between must not be captured, which would show up as four
    // edges here.
    c.run(3000);
    c.assert_clean();
    let text = String::from_utf8(c.sim.elms[i].take_serial().unwrap()).unwrap();
    let mut fields = text.split_whitespace();
    let edges: u32 = fields.next().expect("a count").parse().unwrap();
    let apart: i32 = fields.next().expect("a cycle difference").parse().unwrap();

    assert_eq!(edges, 2, "two rising edges on ICP1, and no falling ones");
    // The captures are exactly Timer1 at /1, which counts CPU cycles, so the
    // two of them are two `delay(1)`s plus the handful of instructions the
    // sketch runs between the edges (the ISR frame, two `digitalWrite`s and
    // the two calls into `delay`).
    assert!(
        (32_000..32_600).contains(&apart),
        "the edges should be 32_000 cycles apart plus a few instructions, got {apart}"
    );
}

/// `spi.ino` compiled by the same toolchain: `setup()` opens the SPI in
/// master mode, prints `SPCR`, transfers four bytes through `SPI.transfer`,
/// switches to the double-speed divider, transfers one more, and shuts the
/// peripheral down. Every transfer goes through the Arduino core's
/// busy-wait on `SPIF`, so a transfer that never completes hangs the sketch
/// and the console simply stops.
const SPI_UNO_HEX: &str = include_str!("fixtures/spi_uno.hex");

#[test]
fn a_real_sketch_talks_to_the_spi_shift_register() {
    let mut c = Circuit::new(&uno_line(SPI_UNO_HEX));
    let i = c.elm(ElmKind::ArduinoUno);

    // `SPI.begin()` leaves SPCR = MSTR|SPE = 0x50 (master, enabled, and with
    // SPR1:SPR0 = 00 a divider of 4). The sketch prints that byte before its
    // first transfer: four 9600-baud frames of 16_640 cycles = 66_560 by
    // cycle 80_000 — 1000 timesteps of the default 80 cycles.
    c.run(1000);
    c.assert_clean();
    let head = c.sim.elms[i].take_serial().expect("the Uno has a console");
    assert_eq!(String::from_utf8(head).unwrap(), "50\r\n");

    // Each `SPI.transfer(x)` now costs 8 bit times — 32 cycles at the
    // divider of 4, 16 after `setClockDivider(SPI_CLOCK_DIV2)` — and returns
    // the byte the looped-back shift register received, which is the byte
    // sent. `SPI.end()` clears SPE but leaves MSTR, so its `SPCR` reads 0x10.
    c.run(9000);
    c.assert_clean();
    let rest = c.sim.elms[i].take_serial().unwrap();
    assert_eq!(
        String::from_utf8(rest).unwrap(),
        "1 1\r\n2 2\r\n3 3\r\nA5\r\n5A\r\n10\r\n"
    );
}

/// `twi.ino` compiled by the same toolchain: `setup()` opens the TWI through
/// the real `Wire` library — `Wire.begin()`, then two `beginTransmission()` /
/// `write()` / `endTransmission()` probes at different addresses — and prints
/// what `endTransmission()` returned for each. Nothing is on the bus, so both
/// address bytes are NACKed and both probes report 2 ("received NACK on
/// transmit of address"), which the library reaches only by switching on the
/// status code the hardware left in `TWSR`. The sketch blocks on that return
/// value, so this is also the test that TWI operations *finish*: a model that
/// never completes one, or that raises `TWINT` after the STOP and sends the
/// library's own ISR round again, stops the console dead.
const TWI_UNO_HEX: &str = include_str!("fixtures/twi_uno.hex");

#[test]
fn a_real_sketch_probes_the_twi_bus() {
    let mut c = Circuit::new(&uno_line(TWI_UNO_HEX));
    let i = c.elm(ElmKind::ArduinoUno);

    // `Wire.begin()` sets TWBR = ((16_000_000 / 100_000) - 16) / 2 = 72 with
    // no prescaler, so one SCL period is 16 + 2 * 72 = 160 cycles: each probe
    // is a START (160) + the address byte (9 * 160 = 1440) + a STOP (160) =
    // 1760 cycles of bus. The printed text is two lines of "2\r\n", six
    // 9600-baud frames of 16_640 cycles = 99_840, so the whole sketch is
    // about 104_000 cycles — 2000 timesteps of the default 80.
    c.run(2000);
    c.assert_clean();
    let text = c.sim.elms[i].take_serial().expect("the Uno has a console");
    assert_eq!(
        String::from_utf8(text).unwrap(),
        "2\r\n2\r\n",
        "both probes must report an address NACK, and neither may hang"
    );
}

/// `float_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7): float multiply, divide, add, subtract
/// and conversions on operands the compiler cannot fold, printed as the bits
/// of each result, then AccelStepper's step-interval recurrence and a square
/// root.
const FLOAT_UNO_HEX: &str = include_str!("fixtures/float_uno.hex");

#[test]
fn a_real_sketch_gets_the_floating_point_answers_right() {
    // The expected bits are IEEE single precision worked out on the host
    // (numpy float32). SBC and SBCI once set Z from the last byte alone, and
    // `__mulsf3` tests its exponent across two bytes that way: 4.0 * 2.5
    // skipped normalisation and every AccelStepper move ran slow.
    let mut c = Circuit::new(&uno_line_with(FLOAT_UNO_HEX, 65536));
    let i = c.elm(ElmKind::ArduinoUno);
    let mut text = String::new();
    for _ in 0..50 {
        c.run(1);
        let out = c.sim.elms[i].take_serial().expect("the Uno has a console");
        text.push_str(&String::from_utf8(out).unwrap());
        if text.contains("done") {
            break;
        }
    }
    c.assert_clean();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines,
        [
            "41200000", // 4.0 * 2.5 = 10
            "3FCCCCCD", // 4.0 / 2.5 = 1.6
            "40D00000", // 4.0 + 2.5 = 6.5
            "BFC00000", // 2.5 - 4.0 = -1.5
            "41400000", // (float)3 * 4.0 = 12
            "2500",     // (long)(2.5 * 1000)
            "4552988B", // five steps of c - 2c / (4n + 1) from 10689
            "63.246",   // sqrt(4000)
            "done",
        ]
    );
}

/// `pin_trace_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7): after `delay(10)`, `shiftOut` of 0xA5
/// on D2 (data) and D3 (clock), then a `delayMicroseconds(1000)` pulse on D8.
const PIN_TRACE_HEX: &str = include_str!("fixtures/pin_trace_uno.hex");

#[test]
fn a_watched_pin_reports_every_edge_inside_a_timestep_with_its_cycle() {
    use circuit_core::pin_trace::{PinDrive, PinTrace};

    // At 8000 cycles a step the circuit looks at the pins every half
    // millisecond of firmware time. D2, D3 and D8 sit at (0, 48), (0, 64)
    // and (0, 144); each is loaded to ground through 10 kΩ.
    let body = format!(
        "{}\n\
         r 0 48 -32 48 0 10000\n\
         r 0 64 -32 64 0 10000\n\
         r 0 144 -32 144 0 10000\n\
         w -32 48 -32 64 0\n\
         w -32 64 -32 144 0\n\
         g -32 144 -32 160 0\n",
        uno_line_with(PIN_TRACE_HEX, 8000)
    );
    let mut c = Circuit::new(&body);
    let (data, clock, pulse) = (c.node_at(0, 48), c.node_at(0, 64), c.node_at(0, 144));
    let unwatched = c.node_at(0, 224); // D13

    let mut traces: [Vec<PinTrace>; 3] = Default::default();
    let mut cursors = [0u64; 3];
    let mut clock_high_at_a_step_end = false;
    for _ in 0..60 {
        for n in [data, clock, pulse] {
            c.sim.st.pin_traces.watch(n as i32);
        }
        c.run(1);
        for (i, n) in [data, clock, pulse].into_iter().enumerate() {
            let trace = c.sim.st.pin_traces.read(n as i32, &mut cursors[i]);
            traces[i].push(trace.expect("a watched pin is traced"));
        }
        assert!(c.sim.st.pin_traces.read(unwatched as i32, &mut 0).is_none());
        clock_high_at_a_step_end |= c.v(0, 64) > 2.5;
    }
    c.assert_clean();

    // One trace a step, each starting where the last one ended, and every
    // edge inside its own step's span.
    for pin in &traces {
        for pair in pin.windows(2) {
            assert_eq!(pair[1].from, pair[0].to);
            assert_eq!(pair[1].start, pair[0].end());
        }
        for t in pin {
            assert!(t.edges.iter().all(|e| (t.from..=t.to).contains(&e.cycle)));
        }
    }

    // Cycles where the pin went from one drive to another. `pinMode(OUTPUT)`
    // is itself an edge (released to low), which is not a falling edge.
    let edges = |pin: &[PinTrace], was: PinDrive, to: PinDrive| -> Vec<u64> {
        let mut prev = pin[0].start;
        let mut out = Vec::new();
        for e in pin.iter().flat_map(|t| t.edges.iter()) {
            if prev == was && e.drive == to {
                out.push(e.cycle);
            }
            prev = e.drive;
        }
        out
    };
    let data_at = |cycle: u64| {
        traces[0]
            .iter()
            .find(|t| (t.from..=t.to).contains(&cycle))
            .map(|t| t.drive_at(cycle))
    };

    // Eight clock pulses, and the data bit standing at each rising edge
    // spells 0xA5, most significant bit first.
    let rising = edges(&traces[1], PinDrive::Low, PinDrive::High);
    let falling = edges(&traces[1], PinDrive::High, PinDrive::Low);
    assert_eq!(rising.len(), 8, "{rising:?}");
    assert_eq!(falling.len(), 8, "{falling:?}");
    let byte = rising.iter().fold(0u8, |acc, &at| {
        (acc << 1) | u8::from(data_at(at) == Some(PinDrive::High))
    });
    assert_eq!(byte, 0xA5);

    // The whole byte went out between two looks at the pins, so the circuit's
    // own voltage never once caught the clock high. Stepped once: the clock
    // rose at cycle 160_447 and every 211 cycles after, all inside the step
    // spanning 160_010..168_010.
    let byte_step = traces[1]
        .iter()
        .find(|t| (t.from..=t.to).contains(&rising[0]))
        .unwrap();
    assert_eq!(
        byte_step.edges.len(),
        16,
        "all sixteen clock edges fall inside one timestep: {byte_step:?}"
    );
    assert!(!clock_high_at_a_step_end);

    // The pulse: 1000 µs is 16_000 cycles at 16 MHz, plus the calls around it.
    // Stepped once: up at 162_057, down at 178_192 — 16_135 cycles, two
    // timesteps later, so the trace has to carry the level across steps.
    let up = edges(&traces[2], PinDrive::Low, PinDrive::High);
    let down = edges(&traces[2], PinDrive::High, PinDrive::Low);
    assert_eq!((up.len(), down.len()), (1, 1), "{up:?} {down:?}");
    let width = down[0] - up[0];
    assert!(
        (16_000..16_400).contains(&width),
        "pulse width {width} cycles"
    );
    assert!((traces[2][0].seconds(width) - 1e-3).abs() < 25e-6);
}

// ---------------------------------------------------------------------------
// Arduino Nano
// ---------------------------------------------------------------------------

/// `nano_analog.ino.txt`, compiled by arduino-cli for
/// `arduino:avr:nano:cpu=atmega328` (1.8.8, avr-gcc
/// 7.3.0-atmel3.6.1-arduino7): A6, A7 and D2 printed every 50 ms.
const NANO_ANALOG_HEX: &str = include_str!("fixtures/nano_analog.hex");

/// A Nano at (0, 0) running `hex` at 16 000 cycles (1 ms) a step. Its
/// left column is TX, RX, RST, GND, D2..D12 from (0, 16) down; the right
/// column D13, 3V3, AREF, A0..A7, 5V, RST, GND, VIN from (128, 16) down.
fn nano_line(hex: &str) -> String {
    let mut e = ArduinoElm::new_board(&circuit_core::elm::arduino::NANO, 0, 0);
    e.cycles_per_step = 16_000;
    e.set_firmware_hex(hex).expect("the fixture loads");
    e.dump()
}

const NANO_A6: (i32, i32) = (128, 160);
const NANO_A7: (i32, i32) = (128, 176);
const NANO_D2: (i32, i32) = (0, 80);
const NANO_RST_LEFT: (i32, i32) = (0, 48);
const NANO_RST_RIGHT: (i32, i32) = (128, 208);

fn nano_printed(c: &mut Circuit, steps: u32) -> String {
    let b = c.elm(ElmKind::ArduinoNano);
    let mut text = String::new();
    for _ in 0..steps {
        c.run(1);
        let out = c.sim.elms[b].take_serial().expect("a console");
        text.push_str(&String::from_utf8(out).unwrap());
    }
    text
}

#[test]
fn the_nano_reads_its_analog_only_pins_a6_and_a7() {
    // 2.5 V on A6 and 1.25 V on A7 against the 5 V reference: 512 and 256.
    // D2 is grounded through 1 Ω, so its pull-up reads low.
    let body = join(&[
        nano_line(NANO_ANALOG_HEX),
        format!("R {} {} 176 160 0 0 40 2.5 0 0 0.5", NANO_A6.0, NANO_A6.1),
        format!("R {} {} 176 176 0 0 40 1.25 0 0 0.5", NANO_A7.0, NANO_A7.1),
        res(NANO_D2, (-32, 80), 1.0),
        gnd((-32, 80)),
    ]);
    let mut c = Circuit::new(&body);
    assert!(c.sim.bad_connection_list.is_empty());
    let text = nano_printed(&mut c, 200);
    c.assert_clean();
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.len() >= 3, "{text:?}");
    assert!(lines.iter().all(|l| *l == "512 256 0"), "{text:?}");
    let mut info = vec![String::new(); 10];
    c.sim.elms[0].get_info(&mut info);
    assert_eq!(info[0], "Arduino Nano");
}

#[test]
fn either_of_the_nanos_reset_pins_holds_it() {
    for rst in [NANO_RST_LEFT, NANO_RST_RIGHT] {
        let body = join(&[
            nano_line(NANO_ANALOG_HEX),
            res(rst, (rst.0 + 32, rst.1), 1.0),
            gnd((rst.0 + 32, rst.1)),
        ]);
        let mut c = Circuit::new(&body);
        assert_eq!(nano_printed(&mut c, 200), "", "held by {rst:?}");
        // Both RESET posts are the same net on the board.
        assert!(c.v(NANO_RST_LEFT.0, NANO_RST_LEFT.1) < 0.1);
        assert!(c.v(NANO_RST_RIGHT.0, NANO_RST_RIGHT.1) < 0.1);
    }
    // Left alone, the reset pull-up holds both high and the sketch runs.
    let mut c = Circuit::new(&nano_line(NANO_ANALOG_HEX));
    assert!(!nano_printed(&mut c, 200).is_empty());
    assert!(c.v(NANO_RST_RIGHT.0, NANO_RST_RIGHT.1) > 4.9);
}

#[test]
fn the_nano_is_its_own_kind_with_thirty_posts_and_survives_reload() {
    let line = nano_line(NANO_ANALOG_HEX);
    assert!(line.starts_with("245 0 0 128 256 0 16000 "), "{line}");
    let mut c = Circuit::new(&line);
    let e = &c.sim.elms[0];
    assert_eq!(e.kind(), ElmKind::ArduinoNano);
    assert_eq!(e.post_count(), 30);
    assert_eq!((e.post(29).x, e.post(29).y), (128, 240), "VIN");
    c.reload();
    assert_eq!(c.sim.elms[0].kind(), ElmKind::ArduinoNano);
    assert!(nano_printed(&mut c, 100).contains("\r\n"));
    assert!(registry::construct_element("ArduinoNanoElm", 0, 0).is_some());
}

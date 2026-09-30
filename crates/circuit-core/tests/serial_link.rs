// SPDX-License-Identifier: GPL-2.0-or-later
//! Boards talking over a serial line: one board's TX wired to another's RX.
//!
//! The fixtures are the `.ino.txt` sketches next to them, compiled by
//! arduino-cli (`arduino:avr:uno` 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7):
//! `uart_ping_uno` sends "ping N" every 50 ms at 9600 baud; `uart_echo_uno`
//! (9600) and `uart_echo4800_uno` (4800) print each line they receive as
//! "got <line>".

mod harness;

use circuit_core::avr;
use circuit_core::elm::{Elm, ElmKind};
use harness::*;

const PING: &str = include_str!("fixtures/uart_ping_uno.hex");
const ECHO: &str = include_str!("fixtures/uart_echo_uno.hex");
const ECHO_4800: &str = include_str!("fixtures/uart_echo4800_uno.hex");

/// 1 ms timesteps: a byte at 9600 baud is about a millisecond.
const OPTIONS: &str = "$ 1 0.001 10.20027730826997 50 5 50 0.00000000005";

fn uno_at(x: i32, hex: &str) -> String {
    let img = avr::parse_hex(hex).expect("the fixture parses");
    format!(
        "217 {x} 0 {} 240 0 16000 {} {}",
        x + 176,
        img.start,
        avr::b64_encode(&img.bytes)
    )
}

fn net(p: (i32, i32), name: &str) -> String {
    format!("207 {} {} {} {} 0 {name}", p.0, p.1, p.0 - 16, p.1)
}

/// The sender at (0, 0) and the receiver at (400, 0), the sender's D1
/// (TX) on the receiver's D0 (RX) through a label.
fn link(sender: &str, receiver: &str, receiver_first: bool) -> String {
    let mut boards = vec![uno_at(0, sender), uno_at(400, receiver)];
    if receiver_first {
        boards.reverse();
    }
    boards.extend([net((0, 32), "LINE"), net((400, 16), "LINE")]);
    join(&boards)
}

/// Run `steps` and return what each board printed, in element order.
fn consoles(c: &mut Circuit, steps: u32) -> Vec<String> {
    let boards = c.elms(ElmKind::ArduinoUno);
    let mut text = vec![String::new(); boards.len()];
    for _ in 0..steps {
        c.run(1);
        for (i, &b) in boards.iter().enumerate() {
            let out = c.sim.elms[b].take_serial().expect("a console");
            text[i].push_str(&String::from_utf8(out).unwrap());
        }
    }
    text
}

#[test]
fn one_board_hears_another_over_a_serial_line() {
    for receiver_first in [false, true] {
        let mut c = Circuit::with_options(OPTIONS, &link(PING, ECHO, receiver_first));
        assert!(c.sim.bad_connection_list.is_empty());
        let text = consoles(&mut c, 180);
        c.assert_clean();
        let (sent, heard) = if receiver_first {
            (&text[1], &text[0])
        } else {
            (&text[0], &text[1])
        };
        assert!(
            sent.starts_with("ping 0\r\nping 1\r\nping 2\r\n"),
            "{sent:?}"
        );
        assert!(
            heard.starts_with("got ping 0\r\ngot ping 1\r\ngot ping 2\r\n"),
            "receiver first: {receiver_first}: {heard:?}"
        );
    }
}

#[test]
fn a_receiver_at_another_baud_rate_hears_nothing_and_says_so() {
    let mut c = Circuit::with_options(OPTIONS, &link(PING, ECHO_4800, false));
    let text = consoles(&mut c, 120);
    assert!(text[0].starts_with("ping 0"));
    assert_eq!(text[1], "");
    let receiver = c.elms(ElmKind::ArduinoUno)[1];
    let mut info = vec![String::new(); 10];
    c.sim.elms[receiver].get_info(&mut info);
    assert!(info[4].starts_with("serial: "), "{:?}", info);
}

#[test]
fn an_unwired_receiver_hears_nothing() {
    let body = link(PING, ECHO, false).replace("207 400 16 384 16 0 LINE", "");
    let mut c = Circuit::with_options(OPTIONS, &body);
    let text = consoles(&mut c, 120);
    assert!(text[0].starts_with("ping 0"));
    assert_eq!(text[1], "");
}

#[test]
fn tx_shows_the_frames_on_the_pin_bit_by_bit() {
    // D1 belongs to the USART while the transmitter is on. In real time (80
    // cycles, 5 µs, a step) a bit at 9600 baud lasts about 21 steps, so the
    // pin's voltage follows the frames: "p" is 0x70, start bit low, then
    // 0,0,0,0,1,1,1,0 — low for five bit times, then high.
    let body = uno_at(0, PING).replace(" 16000 ", " 80 ");
    let mut c = Circuit::new(&body);
    let mut levels = Vec::new();
    for _ in 0..400 {
        c.run(1);
        levels.push(c.v(0, 32) > 2.5);
    }
    c.assert_clean();
    // Runs of equal level, as (high, steps).
    let runs: Vec<(bool, usize)> = levels.iter().fold(Vec::new(), |mut acc, &h| {
        match acc.last_mut() {
            Some((l, n)) if *l == h => *n += 1,
            _ => acc.push((h, 1)),
        }
        acc
    });
    // Before Serial.begin() D1 is a released input at 0 V; then it idles
    // high, then 'p' starts: five bit times low, three high, one low, and
    // the stop bit. At 1664 cycles a bit that is 104, 62 and 21 steps.
    assert!(!runs[0].0, "{runs:?}");
    assert!(runs[1].0, "idle high once the transmitter is on");
    let (low5, high3, low1) = (runs[2], runs[3], runs[4]);
    assert!(!low5.0 && (102..=106).contains(&low5.1), "{runs:?}");
    assert!(high3.0 && (60..=64).contains(&high3.1), "{runs:?}");
    assert!(!low1.0 && (19..=23).contains(&low1.1), "{runs:?}");
}

/// `esp32c3/serial1.ino.txt`, compiled for `esp32:esp32:esp32c3` (core
/// 3.3.11, default options): Serial1 at 9600 on RX IO4 and TX IO5; each line
/// is printed on the console as "got <line>" and answered as "ack <line>".
const SERIAL1: &[u8] = include_bytes!("fixtures/esp32c3/serial1.bin");

#[test]
fn an_uno_and_an_esp32_talk_over_serial1() {
    // The pinging Uno's D1 to the ESP32-C3's IO4 (Serial1 RX); the ESP32's
    // IO5 (Serial1 TX) to a second Uno's D0, which echoes what it hears.
    // The ESP32 at (400, 0) has IO4 and IO5 on its right header at x = 544.
    let mut esp = circuit_core::elm::esp32c3::Esp32c3Elm::new(400, 0);
    esp.ticks_per_step = 160_000; // 1 ms, real time
    esp.set_firmware_bin(SERIAL1).expect("boots");
    let body = join(&[
        uno_at(0, PING),
        esp.dump(),
        uno_at(800, ECHO),
        net((0, 32), "PING"),
        "207 544 176 560 176 0 PING".to_string(),
        "207 544 160 560 160 0 ACK".to_string(),
        net((800, 16), "ACK"),
    ]);
    let mut c = Circuit::with_options(OPTIONS, &body);
    assert!(c.sim.bad_connection_list.is_empty());
    let esp = c.elm(ElmKind::Esp32c3DevKit);
    let echo = c.elms(ElmKind::ArduinoUno)[1];
    let (mut esp_text, mut echo_text) = (String::new(), String::new());
    for _ in 0..200 {
        c.run(1);
        esp_text.push_str(&String::from_utf8(c.sim.elms[esp].take_serial().unwrap()).unwrap());
        echo_text.push_str(&String::from_utf8(c.sim.elms[echo].take_serial().unwrap()).unwrap());
    }
    c.assert_clean();
    // The Uno starts pinging at once; the ESP32 opens Serial1 only once it
    // has booted, a few milliseconds in, so the start of the first line is
    // lost, as it would be on the bench.
    assert!(
        esp_text.contains("got ping 1\r\ngot ping 2\r\ngot ping 3\r\n"),
        "{esp_text:?}"
    );
    assert!(
        echo_text.contains("got ack ping 1\r\ngot ack ping 2\r\n"),
        "{echo_text:?}"
    );
}

/// `rp2040/serial1.ino.txt`, compiled for
/// `rp2040:rp2040:rpipico:usbstack=nousb` (arduino-pico 6.1.0): Serial1
/// (UART0, TX GP0, RX GP1) at 9600, answering each line as "ack <line>".
const PICO_SERIAL1: &[u8] = include_bytes!("fixtures/rp2040/serial1.bin");

#[test]
fn an_uno_and_a_pico_talk_over_serial1() {
    // The pinging Uno's D1 to the Pico's GP1 (UART0 RX); the Pico's GP0
    // (UART0 TX) to a second Uno's D0, which echoes what it hears.
    let mut pico = circuit_core::elm::pico::PicoElm::new(400, 0);
    pico.ns_per_step = 1_000_000; // 1 ms, real time
    pico.load_firmware_bin(PICO_SERIAL1).expect("boots");
    let body = join(&[
        uno_at(0, PING),
        pico.dump(),
        uno_at(1000, ECHO),
        net((0, 32), "PING"),
        // Header pin 1 (GP0) is a pitch below the board's corner.
        net((400, 32), "PING"),
        net((400, 16), "ACK"),
        net((1000, 16), "ACK"),
    ]);
    let mut c = Circuit::with_options(OPTIONS, &body);
    assert!(c.sim.bad_connection_list.is_empty());
    let echo = c.elms(ElmKind::ArduinoUno)[1];
    let mut echo_text = String::new();
    for _ in 0..250 {
        c.run(1);
        echo_text.push_str(&String::from_utf8(c.sim.elms[echo].take_serial().unwrap()).unwrap());
    }
    c.assert_clean();
    // The Pico's console shows its UART output too.
    let p = c.elm(ElmKind::RaspberryPiPico);
    let pico_out = String::from_utf8(c.sim.elms[p].take_serial().unwrap()).unwrap();
    assert!(pico_out.contains("ack ping 2\r\n"), "{pico_out:?}");
    // The Pico opens Serial1 once it has booted, a few milliseconds in;
    // from the first whole line on, every ping comes back.
    assert!(
        echo_text.contains("got ack ping 1\r\ngot ack ping 2\r\ngot ack ping 3\r\n"),
        "{echo_text:?}"
    );
}

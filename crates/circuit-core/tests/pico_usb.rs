// SPDX-License-Identifier: GPL-2.0-or-later
//! The Pico's default `Serial`: USB CDC through arduino-pico's TinyUSB
//! stack (`dcd_rp2040.c`), enumerated and opened by the model's host.
//!
//! `fixtures/rp2040/usb_serial.ino.txt` compiled by arduino-cli 1.5.1 for
//! `rp2040:rp2040:rpipico` with the default USB stack (arduino-pico 6.1.0).
//! The sketch waits for `Serial` (the host raising DTR), greets, prints
//! millis() / 100 every 100 ms and echoes what it receives.

mod harness;

use circuit_core::elm::pico::PicoElm;
use circuit_core::elm::{Elm, ElmKind};
use circuit_core::rp2040::Rp2040;
use harness::*;

const USB_SERIAL: &[u8] = include_bytes!("fixtures/rp2040/usb_serial.bin");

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
fn the_host_enumerates_the_pico_and_opens_its_serial_port() {
    let mut c = Rp2040::new();
    c.load_flash(USB_SERIAL).unwrap();
    // Before the sketch starts USB, no port.
    console_until(&mut c, 1);
    assert!(!c.bus.usb.open());
    // Pull-up, a millisecond, the bus reset, a millisecond, then a dozen
    // control transfers after the SDK's start-up: the port is open within
    // 30 ms.
    let text = console_until(&mut c, 30);
    assert!(c.bus.usb.open());
    assert_eq!(text, "hello over usb\r\nsqrt2=1.414214\n");
}

#[test]
fn usb_serial_carries_output_and_input() {
    let mut c = Rp2040::new();
    c.load_flash(USB_SERIAL).unwrap();
    let start = console_until(&mut c, 30);
    assert!(start.starts_with("hello over usb"), "{start:?}");
    // Typed text goes to the open port's bulk OUT endpoint.
    c.console_input(b"xy");
    let text = console_until(&mut c, 40);
    assert_eq!(text, "echo=x\r\necho=y\r\n");
    // One line every 100 ms of firmware time.
    let text = console_until(&mut c, 240);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text:?}");
    let n: Vec<u32> = lines.iter().map(|l| l.trim().parse().unwrap()).collect();
    assert!(n.windows(2).all(|w| w[1] == w[0] + 1), "{n:?}");
}

#[test]
fn the_board_hands_usb_serial_to_the_host_console() {
    let mut e = PicoElm::new(0, 0);
    e.load_firmware_bin(USB_SERIAL).unwrap();
    let mut c = Circuit::new(&e.dump());
    let b = c.elm(ElmKind::RaspberryPiPico);
    // 5 µs of firmware a step: 30 ms.
    c.run(6_000);
    let text = String::from_utf8(c.sim.elms[b].take_serial().unwrap()).unwrap();
    assert!(text.starts_with("hello over usb\r\n"), "{text:?}");
    c.sim.elms[b].serial_input(b"q");
    c.run(2_000);
    let text = String::from_utf8(c.sim.elms[b].take_serial().unwrap()).unwrap();
    assert!(text.contains("echo=q\r\n"), "{text:?}");
}

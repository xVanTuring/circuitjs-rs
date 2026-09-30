// SPDX-License-Identifier: GPL-2.0-or-later
//! LED display modules with their own driver chip, wired to a board and
//! driven by the libraries sketches use with them.
//!
//! `elm::ledmodules`' unit tests take each chip through its protocol a bit
//! at a time; these run the real libraries on the Uno and read back the
//! chip's registers (`Elm::display_memory`) after each step of the sketch.

mod harness;

use circuit_core::avr;
use circuit_core::elm::ElmKind;
use harness::*;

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

/// Run until the board has printed the whole line `line`, or `limit` steps.
fn run_until_line(c: &mut Circuit, line: &str, limit: u32) -> String {
    let uno = c.elm(ElmKind::ArduinoUno);
    let mut text = String::new();
    for _ in 0..limit {
        c.run(1);
        let out = c.sim.elms[uno].take_serial().expect("a console");
        text.push_str(&String::from_utf8(out).unwrap());
        if text.lines().any(|l| l == line) && text.ends_with('\n') {
            break;
        }
    }
    text
}

fn memory(c: &Circuit, kind: ElmKind) -> Vec<u8> {
    c.sim.elms[c.elm(kind)].display_memory().expect("a display")
}

fn info(c: &Circuit, kind: ElmKind) -> Vec<String> {
    let mut arr = vec![String::new(); 10];
    c.sim.elms[c.elm(kind)].get_info(&mut arr);
    arr
}

// ---------------------------------------------------------------------------
// TM1637
// ---------------------------------------------------------------------------

/// `tm1637_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7) with TM1637 1.2.0 (TM1637Display):
/// CLK on D2, DIO on D3; 1234, 15:30, -12, then off.
const TM1637_HEX: &str = include_str!("fixtures/tm1637_uno.hex");

/// A board and a TM1637 module at (-240, 32) — CLK, DIO, VCC, GND down its
/// left edge — with CLK and DIO on labelled nets to D2 and D3.
fn board_and_tm1637(cycles_per_step: u32, board_first: bool) -> String {
    let mut parts = vec![
        uno(TM1637_HEX, cycles_per_step),
        "236 -240 32 -64 80 0".to_string(),
    ];
    if !board_first {
        parts.reverse();
    }
    parts.extend([
        net((0, 48), "CLK"),
        net((0, 64), "DIO"),
        net((-240, 32), "CLK"),
        net((-240, 48), "DIO"),
        "R -240 64 -288 64 0 0 40 5 0 0 0.5".to_string(),
        gnd((-240, 80)),
    ]);
    join(&parts)
}

#[test]
fn tm1637display_shows_numbers_the_colon_and_brightness() {
    // Segment codes from TM1637Display's digitToSegment table: 1 = 06h,
    // 2 = 5Bh, 3 = 4Fh, 4 = 66h, 5 = 6Dh, 0 = 3Fh; the minus sign is 40h and
    // the colon is bit 7 of the second digit (showDots with 0b01000000).
    // Display control is 88h | brightness while on, 80h | brightness off.
    for (cycles_per_step, board_first) in [(65536, true), (65536, false), (8000, true)] {
        let what = format!("{cycles_per_step} cycles a step, board first: {board_first}");
        let mut c = Circuit::new(&board_and_tm1637(cycles_per_step, board_first));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{what}: {:?}",
            c.sim.bad_connection_list
        );
        run_until_line(&mut c, "1234", 3000);
        c.assert_clean();
        assert_eq!(
            memory(&c, ElmKind::Tm1637),
            [0x06, 0x5B, 0x4F, 0x66, 0, 0, 1, 7],
            "{what}"
        );
        assert_eq!(info(&c, ElmKind::Tm1637)[1], "[12 34]", "{what}");
        assert_eq!(info(&c, ElmKind::Tm1637)[2], "brightness = 14/16", "{what}");

        run_until_line(&mut c, "15:30", 3000);
        assert_eq!(
            memory(&c, ElmKind::Tm1637),
            [0x06, 0x6D | 0x80, 0x4F, 0x3F, 0, 0, 1, 2],
            "{what}"
        );
        assert_eq!(info(&c, ElmKind::Tm1637)[1], "[15:30]", "{what}");
        assert_eq!(info(&c, ElmKind::Tm1637)[2], "brightness = 4/16", "{what}");

        // -12 without leading zeros: blank, minus, 1, 2 (the info line keeps
        // the colon's place between the second and third digits).
        run_until_line(&mut c, "-12", 3000);
        assert_eq!(memory(&c, ElmKind::Tm1637)[..4], [0x00, 0x40, 0x06, 0x5B]);
        assert_eq!(info(&c, ElmKind::Tm1637)[1], "[ - 12]", "{what}");

        run_until_line(&mut c, "off", 3000);
        assert_eq!(
            memory(&c, ElmKind::Tm1637),
            [0, 0, 0, 0, 0, 0, 0, 7],
            "{what}"
        );
        assert_eq!(info(&c, ElmKind::Tm1637)[2], "display off", "{what}");
    }
}

#[test]
fn an_unpowered_tm1637_takes_nothing_in() {
    let body = board_and_tm1637(65536, true)
        .replace("R -240 64 -288 64 0 0 40 5 0 0 0.5", "g -240 64 -288 64 0");
    let mut c = Circuit::new(&body);
    run_until_line(&mut c, "1234", 3000);
    assert_eq!(info(&c, ElmKind::Tm1637)[1], "unpowered");
    assert_eq!(memory(&c, ElmKind::Tm1637), [0; 8]);
}

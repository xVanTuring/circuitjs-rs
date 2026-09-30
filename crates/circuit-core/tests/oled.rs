// SPDX-License-Identifier: GPL-2.0-or-later
//! The SSD1306 OLED module, wired into circuits and driven by the real
//! Adafruit library.
//!
//! `elm::oled`'s unit tests drive the controller through the byte stream
//! Adafruit_SSD1306 sends; these check what only a circuit can: that the
//! module hears the bus it is wired to at its address, that it needs its
//! supply, and that a sketch's drawing ends up in GDDRAM bit for bit.

mod harness;

use circuit_core::avr;
use circuit_core::elm::oled::COLS;
use circuit_core::elm::ElmKind;
use harness::*;

/// `ssd1306_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7) with Adafruit SSD1306 2.5.17, Adafruit
/// GFX 1.12.6 and Adafruit BusIO 1.17.4: a frame, a pixel, a filled
/// rectangle and "Hi", then invert, dim and off, a line printed after each.
const SSD1306_HEX: &str = include_str!("fixtures/ssd1306_uno.hex");

/// A Uno at (0, 0) and an OLED module at (400, 0) — GND (400, 16), VCC
/// (400, 32), SCL (400, 48), SDA (400, 64) — with its own 5 V rail, SDA and
/// SCL wired to A4 (176, 96) and A5 (176, 112). Wires, not labels: the I²C
/// bus seats a slave on the very nodes its posts are on, and a label joins
/// its two ends through a source rather than making them one node. The two
/// wires cross without joining, as the module's pin order and the Uno's
/// disagree. `module` is the module's dump line.
fn board_and_oled(cycles_per_step: u32, module: &str, board_first: bool) -> String {
    let img = avr::parse_hex(SSD1306_HEX).expect("the fixture parses");
    let board = format!(
        "217 0 0 176 240 0 {cycles_per_step} {} {}",
        img.start,
        avr::b64_encode(&img.bytes)
    );
    let mut parts = vec![board, module.to_string()];
    if !board_first {
        parts.reverse();
    }
    parts.extend([
        wire((176, 96), (336, 96)),
        wire((336, 96), (336, 64)),
        wire((336, 64), (400, 64)),
        wire((176, 112), (352, 112)),
        wire((352, 112), (352, 48)),
        wire((352, 48), (400, 48)),
        "R 400 32 360 32 0 0 40 5 0 0 0.5".to_string(),
        gnd((400, 16)),
    ]);
    join(&parts)
}

const OLED_128X64: &str = "235 400 0 712 160 0 60 64";

/// Run until the board has printed the whole line `line`, or `limit` steps,
/// and then one step more: the board runs its firmware after every element
/// has finished the step, so the module takes the step's last transactions
/// in the next one.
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
    c.run(1);
    let out = c.sim.elms[uno].take_serial().expect("a console");
    text.push_str(&String::from_utf8(out).unwrap());
    text
}

/// The module's GDDRAM (1024 bytes) and the panel as shown (one byte per
/// pixel, row by row).
fn memory(c: &Circuit) -> (Vec<u8>, Vec<u8>) {
    let mut m = c.sim.elms[c.elm(ElmKind::Ssd1306)]
        .display_memory()
        .expect("a display");
    let shown = m.split_off(1024);
    (m, shown)
}

fn shown(c: &Circuit, x: usize, y: usize) -> bool {
    memory(c).1[y * COLS + x] != 0
}

fn info(c: &Circuit) -> Vec<String> {
    let mut arr = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Ssd1306)].get_info(&mut arr);
    arr
}

/// The buffer the sketch draws, worked out from Adafruit GFX by hand. Byte
/// `page * 128 + x` holds column `x` of rows `8 * page` .. `8 * page + 7`,
/// the top row in bit 0.
fn expected_gram() -> Vec<u8> {
    let mut g = vec![0u8; 1024];
    let mut set = |x: usize, y: usize| g[(y / 8) * COLS + x] |= 1 << (y % 8);
    // drawRect(0, 0, 128, 64): rows 0 and 63, columns 0 and 127.
    for x in 0..128 {
        set(x, 0);
        set(x, 63);
    }
    for y in 0..64 {
        set(0, y);
        set(127, y);
    }
    // drawPixel(64, 32).
    set(64, 32);
    // fillRect(100, 40, 10, 5): columns 100..=109, rows 40..=44.
    for x in 100..110 {
        for y in 40..45 {
            set(x, y);
        }
    }
    // "Hi" at (4, 4) in glcdfont.c's 5x7 font, 6 pixels a character: each
    // glyph byte is one column, bit 0 at the top.
    let glyphs: [[u8; 5]; 2] = [
        [0x7F, 0x08, 0x08, 0x08, 0x7F], // 'H'
        [0x00, 0x44, 0x7D, 0x40, 0x00], // 'i'
    ];
    for (i, glyph) in glyphs.iter().enumerate() {
        for (dx, &bits) in glyph.iter().enumerate() {
            for row in 0..8 {
                if bits & (1 << row) != 0 {
                    set(4 + 6 * i + dx, 4 + row);
                }
            }
        }
    }
    g
}

#[test]
fn the_adafruit_library_draws_into_gddram_bit_for_bit() {
    // At 65536 cycles a step one step holds dozens of I2C transactions; at
    // 8000 each 32-byte transaction of display() (46 080 cycles) is spread
    // over six steps.
    for (cycles_per_step, board_first) in [(65536, true), (65536, false), (8000, true)] {
        let what = format!("{cycles_per_step} cycles a step, board first: {board_first}");
        let mut c = Circuit::new(&board_and_oled(cycles_per_step, OLED_128X64, board_first));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{what}: {:?}",
            c.sim.bad_connection_list
        );
        let text = run_until_line(&mut c, "drawn", 4000);
        c.assert_clean();
        assert_eq!(text, "drawn\r\n", "{what}");
        let (gram, _) = memory(&c);
        let want = expected_gram();
        for (i, (g, w)) in gram.iter().zip(&want).enumerate() {
            assert_eq!(g, w, "{what}: page {} column {}", i / 128, i % 128);
        }
        // Page 0, column 4: the frame's top row and the top four rows of
        // H's first column (7Fh's low nibble, shifted up four): F1h.
        assert_eq!(gram[4], 0xF1, "{what}");
        // The panel shows it the right way up.
        assert!(shown(&c, 0, 0) && shown(&c, 127, 63) && shown(&c, 64, 32));
        assert!(!shown(&c, 64, 31) && !shown(&c, 1, 1));
        assert_eq!(info(&c)[2], "contrast = 207", "{what}: CFh for 128x64");
    }
}

#[test]
fn invert_dim_and_off_reach_the_panel() {
    let mut c = Circuit::new(&board_and_oled(65536, OLED_128X64, true));
    run_until_line(&mut c, "inverted", 4000);
    assert_eq!(info(&c)[3], "inverted");
    assert!(!shown(&c, 0, 0) && shown(&c, 1, 1));
    run_until_line(&mut c, "dimmed", 4000);
    assert_eq!(info(&c)[2], "contrast = 0", "dim(true) sends 81h 00h");
    run_until_line(&mut c, "off", 4000);
    assert_eq!(info(&c)[2], "display off");
    assert!(memory(&c).1.iter().all(|&p| p == 0), "a dark panel");
}

#[test]
fn a_module_at_the_other_address_or_unpowered_shows_nothing() {
    // The sketch talks to 0x3C: a module strapped to 0x3D is not addressed.
    let at_3d = OLED_128X64.replace(" 60 64", " 61 64");
    let mut c = Circuit::new(&board_and_oled(65536, &at_3d, true));
    run_until_line(&mut c, "drawn", 4000);
    let (gram, panel) = memory(&c);
    assert!(gram.iter().all(|&b| b == 0));
    assert!(panel.iter().all(|&p| p == 0));
    assert_eq!(info(&c)[2], "display off");

    let body = board_and_oled(65536, OLED_128X64, true)
        .replace("R 400 32 360 32 0 0 40 5 0 0 0.5", "g 400 32 360 32 0");
    let mut c = Circuit::new(&body);
    run_until_line(&mut c, "drawn", 4000);
    assert_eq!(info(&c)[2], "unpowered");
    assert!(memory(&c).0.iter().all(|&b| b == 0));
}

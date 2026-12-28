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

// ---------------------------------------------------------------------------
// MAX7219
// ---------------------------------------------------------------------------

/// `max7219_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7) with LedControl 1.0.6: two chained
/// modules on D12 (DIN), D11 (CLK) and D10 (CS); a few rows and dots, then
/// the second shut down and the first's scan limited to four rows.
const MAX7219_HEX: &str = include_str!("fixtures/max7219_uno.hex");

/// Module A at (-400, 0) and module B at (-400, 160): VCC, GND, DIN, CS, CLK
/// down the left edge, DOUT on the right edge level with DIN (x + 176).
/// A's DIN is on D12's net, A's DOUT is wired to B's DIN, CS and CLK go to
/// both on labelled nets. `order` lists the board ("U") and the modules
/// ("A", "B") in the order the file has them.
fn board_and_matrices(cycles_per_step: u32, order: &str) -> String {
    let module = |y: i32| format!("237 -400 {y} -224 {} 0", y + 64);
    let mut parts: Vec<String> = order
        .chars()
        .map(|c| match c {
            'U' => uno(MAX7219_HEX, cycles_per_step),
            'A' => module(0),
            _ => module(160),
        })
        .collect();
    for y in [0, 160] {
        parts.push(format!("R -400 {y} -448 {y} 0 0 40 5 0 0 0.5"));
        parts.push(gnd((-400, y + 16)));
        parts.push(net((-400, y + 48), "CS"));
        parts.push(net((-400, y + 64), "CLK"));
    }
    parts.extend([
        net((-400, 32), "DIN"),
        // A's DOUT (-224, 32) down and round to B's DIN (-400, 192).
        wire((-224, 32), (-208, 32)),
        wire((-208, 32), (-208, 128)),
        wire((-208, 128), (-464, 128)),
        wire((-464, 128), (-464, 192)),
        wire((-464, 192), (-400, 192)),
        net((0, 208), "DIN"), // D12
        net((0, 192), "CLK"), // D11
        net((0, 176), "CS"),  // D10
    ]);
    join(&parts)
}

/// Both modules' memories in element order: eight digit registers, decode
/// mode, intensity, scan limit, shut down (1/0), display test (1/0).
fn matrices(c: &Circuit) -> Vec<Vec<u8>> {
    c.elms(ElmKind::Max7219)
        .into_iter()
        .map(|i| c.sim.elms[i].display_memory().expect("a display"))
        .collect()
}

#[test]
fn ledcontrol_drives_a_chain_of_two_matrices_whatever_the_order() {
    // LedControl sends each command to one chip as 32 bits, the far chip's
    // two bytes (a no-op for it, or the other way round) first: the chain is
    // one 32-bit shift register, and LOAD latches both halves. What each
    // chip ends up holding, from the sketch:
    //   A: row 0 = 1010 0101 (setRow), row 7 = column 7 = bit 0 (setLed),
    //      intensity 8, scan limit 7, no decode, awake;
    //   B: column 0 (bit 7) in rows 0..3 (setColumn with F0h), intensity 3.
    // Then B is shut down and A's scan limit becomes 3.
    for (cycles_per_step, order) in [
        (65536, "UAB"),
        (65536, "BAU"),
        (65536, "ABU"),
        (65536, "UBA"),
        (8000, "UAB"),
    ] {
        let what = format!("{cycles_per_step} cycles a step, order {order}");
        let mut c = Circuit::new(&board_and_matrices(cycles_per_step, order));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{what}: {:?}",
            c.sim.bad_connection_list
        );
        let a_first = order.find('A') < order.find('B');
        let split = |m: Vec<Vec<u8>>| {
            if a_first {
                (m[0].clone(), m[1].clone())
            } else {
                (m[1].clone(), m[0].clone())
            }
        };
        run_until_line(&mut c, "drawn", 3000);
        // The modules replay the board's trace a step or two later.
        c.run(3);
        c.assert_clean();
        let (a, b) = split(matrices(&c));
        assert_eq!(a, [0xA5, 0, 0, 0, 0, 0, 0, 0x01, 0, 8, 7, 0, 0], "{what}");
        assert_eq!(
            b,
            [0x80, 0x80, 0x80, 0x80, 0, 0, 0, 0, 0, 3, 7, 0, 0],
            "{what}"
        );

        run_until_line(&mut c, "changed", 3000);
        c.run(3);
        let (a, b) = split(matrices(&c));
        assert_eq!(a[10], 3, "{what}: A's scan limit");
        assert_eq!(b[11], 1, "{what}: B shut down");
    }
}

/// Module A is a MAX7219 8-digit 7-segment display (`260`, DOUT at `x + 288`)
/// chained into an 8×8 matrix (`237`) as module B, driven by the same
/// LedControl sketch as `board_and_matrices`.
fn board_and_seg8_chain(cycles_per_step: u32, order: &str) -> String {
    let seg8 = |y: i32| format!("260 -400 {y} -112 {} 0", y + 64);
    let matrix = |y: i32| format!("237 -400 {y} -224 {} 0", y + 64);
    let mut parts: Vec<String> = order
        .chars()
        .map(|c| match c {
            'U' => uno(MAX7219_HEX, cycles_per_step),
            'A' => seg8(0),
            _ => matrix(160),
        })
        .collect();
    for y in [0, 160] {
        parts.push(format!("R -400 {y} -448 {y} 0 0 40 5 0 0 0.5"));
        parts.push(gnd((-400, y + 16)));
        parts.push(net((-400, y + 48), "CS"));
        parts.push(net((-400, y + 64), "CLK"));
    }
    parts.extend([
        net((-400, 32), "DIN"),
        // A's DOUT (-112, 32) down and round to B's DIN (-400, 192).
        wire((-112, 32), (-96, 32)),
        wire((-96, 32), (-96, 128)),
        wire((-96, 128), (-464, 128)),
        wire((-464, 128), (-464, 192)),
        wire((-464, 192), (-400, 192)),
        net((0, 208), "DIN"), // D12
        net((0, 192), "CLK"), // D11
        net((0, 176), "CS"),  // D10
    ]);
    join(&parts)
}

#[test]
fn max7219_seg8_chains_with_matrix_under_ledcontrol() {
    for order in ["UAB", "BAU"] {
        let mut c = Circuit::new(&board_and_seg8_chain(65536, order));
        assert!(
            c.sim.bad_connection_list.is_empty(),
            "{order}: {:?}",
            c.sim.bad_connection_list
        );
        run_until_line(&mut c, "drawn", 3000);
        c.run(3);
        c.assert_clean();
        assert_eq!(
            memory(&c, ElmKind::Max7219Seg8),
            [0xA5, 0, 0, 0, 0, 0, 0, 0x01, 0, 8, 7, 0, 0],
            "{order}: seg8 registers"
        );
        assert_eq!(
            memory(&c, ElmKind::Max7219),
            [0x80, 0x80, 0x80, 0x80, 0, 0, 0, 0, 0, 3, 7, 0, 0],
            "{order}: downstream matrix registers via seg8 DOUT"
        );
        let seg8_info = info(&c, ElmKind::Max7219Seg8);
        assert_eq!(seg8_info[0], "MAX7219 8-digit 7-segment");
        // Digit 7 holds 0x01 (segment G = '-'); digit 0 holds 0xA5 (DP + B + E + G = '?').
        assert_eq!(seg8_info[1], "[-      ?.]");
        assert_eq!(seg8_info[2], "intensity = 8/15");
    }
}

/// Drive a standalone MAX7219 8-digit module (`260`) via three LogicInputs
/// (voltage-fallback path, no microcontroller) with Code B decode, decimal
/// points, display test, shutdown, and save/reload.
#[test]
fn max7219_seg8_code_b_display_and_info_over_logic_inputs() {
    let text = join(&[
        "260 0 0 288 64 0".to_string(),
        "R 0 0 -48 0 0 0 40 5 0 0 0.5".to_string(),
        gnd((0, 16)),
        // DIN, CS, CLK driven by LogicInputs (post at x1, y1; high = 5V).
        "L 0 32 -64 32 0 0 false 5 0".to_string(),
        "L 0 48 -64 48 0 0 false 5 0".to_string(),
        "L 0 64 -64 64 0 0 false 5 0".to_string(),
    ]);
    let mut c = Circuit::new(&text);
    assert!(c.sim.bad_connection_list.is_empty());
    let inputs = c.elms(ElmKind::LogicInput);
    let (din_i, cs_i, clk_i) = (inputs[0], inputs[1], inputs[2]);

    let set_in = |c: &mut Circuit, idx: usize, high: bool| {
        let cur = c.sim.elms[idx].base().volts[0] > 2.5;
        if cur != high {
            c.sim.elms[idx].toggle();
            c.sim.analyze_circuit();
        }
    };
    let send = |c: &mut Circuit, addr: u8, data: u8| {
        let word = (u16::from(addr) << 8) | u16::from(data);
        set_in(c, cs_i, false);
        c.run(1);
        for bit in (0..16).rev() {
            set_in(c, clk_i, false);
            set_in(c, din_i, word & (1 << bit) != 0);
            c.run(1);
            set_in(c, clk_i, true);
            c.run(1);
        }
        set_in(c, clk_i, false);
        c.run(1);
        set_in(c, cs_i, true);
        c.run(1);
    };

    // Power up & configure Code B on all 8 digits.
    c.run(2);
    send(&mut c, 0x0C, 1);
    send(&mut c, 0x0B, 7);
    send(&mut c, 0x0A, 10);
    send(&mut c, 0x09, 0xFF);
    // Digit 7 down to 0: "H-12.34PL"
    for (addr, val) in [
        (8, 0x0C),
        (7, 0x0A),
        (6, 0x01),
        (5, 0x82),
        (4, 0x03),
        (3, 0x04),
        (2, 0x0E),
        (1, 0x0D),
    ] {
        send(&mut c, addr, val);
    }
    c.assert_clean();
    let i = info(&c, ElmKind::Max7219Seg8);
    assert_eq!(i[0], "MAX7219 8-digit 7-segment");
    assert_eq!(i[1], "[H-12.34PL]");
    assert_eq!(i[2], "intensity = 10/15");
    assert_eq!(i[3], "scan limit = 7");
    assert_eq!(i[4], "decode = 11111111");

    // Display test lights all digits and DPs.
    send(&mut c, 0x0F, 1);
    let i = info(&c, ElmKind::Max7219Seg8);
    assert_eq!(i[1], "[8.8.8.8.8.8.8.8.]");
    assert_eq!(i[2], "display test");

    // Shut down blanks the glass.
    send(&mut c, 0x0F, 0);
    send(&mut c, 0x0C, 0);
    let i = info(&c, ElmKind::Max7219Seg8);
    assert_eq!(i[1], "[        ]");
    assert_eq!(i[2], "shut down");

    // Dump and reload round-trips cleanly.
    let dumped = circuit_core::parse::dump_circuit(&c.sim);
    let c2 = Circuit::new(&dumped);
    assert_eq!(c2.elms(ElmKind::Max7219Seg8).len(), 1);
    assert!(c2.sim.bad_connection_list.is_empty());
}

#[test]
fn an_unpowered_max7219_seg8_reports_unpowered() {
    let text = join(&[
        "260 0 0 288 64 0".to_string(),
        gnd((0, 0)),
        gnd((0, 16)),
        gnd((0, 32)),
        gnd((0, 48)),
        gnd((0, 64)),
    ]);
    let mut c = Circuit::new(&text);
    c.run(2);
    assert_eq!(
        info(&c, ElmKind::Max7219Seg8)[0],
        "MAX7219 8-digit 7-segment"
    );
    assert_eq!(info(&c, ElmKind::Max7219Seg8)[1], "unpowered");
    assert_eq!(
        memory(&c, ElmKind::Max7219Seg8),
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]
    );
}

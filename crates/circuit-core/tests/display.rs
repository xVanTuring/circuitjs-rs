// SPDX-License-Identifier: GPL-2.0-or-later
//! The I²C display modules, wired into real circuits.
//!
//! What each layer below this already covers, so that these tests do not
//! repeat it: `avr::twi`'s unit tests take the ATmega's TWI from a register
//! write to a list of bus events, `i2c`'s route those events to the slave
//! each transaction addressed, and `elm::display`'s drive an HD44780 through
//! the exact byte sequence `LiquidCrystal_I2C` emits. What is left — and what
//! is here — is the part only a circuit can answer: that the module attaches
//! to the nodes its posts sit on, that wiring decides whether it hears
//! anything, and that it needs its supply.

mod harness;

use circuit_core::elm::{display::ADDR_PCF8574A, ElmKind};
use circuit_core::i2c::I2cEvent;

use harness::*;

/// An LCD module anchored at (0, 0). Its four posts run down the left edge on
/// a 16-unit pitch starting 16 below the anchor: GND (0, 16), VCC (0, 32),
/// SDA (0, 48), SCL (0, 64).
const LCD: &str = "218 0 0 208 96 0 39
";
const POST_GND: (i32, i32) = (0, 16);
const POST_VCC: (i32, i32) = (0, 32);
const POST_SDA: (i32, i32) = (0, 48);
const POST_SCL: (i32, i32) = (0, 64);

/// A 5 V supply on VCC/GND, left of the module so nothing crosses it.
const SUPPLY: &str = "\
w 0 16 -64 16 0
g -64 16 -64 32 0
w 0 32 -32 32 0
R -32 32 -32 0 0 0 40 5 0 0 0.5
";

/// Two wires taking SDA and SCL out to where a master can be wired to them.
const BUS: &str = "\
w 0 48 -96 48 0
w 0 64 -96 64 0
";

/// `LiquidCrystal_I2C`'s `pulseEnable`: the same data three times, with E
/// (P2) low, high, then low. The controller latches on the falling edge.
fn pulse(out: &mut Vec<I2cEvent>, value: u8) {
    for v in [value, value | 0x04, value & !0x04] {
        out.push(I2cEvent::Written(v));
    }
}

/// `LiquidCrystal_I2C`'s `send`: the high nibble then the low one, with RS
/// (P0) carried in both.
fn send(out: &mut Vec<I2cEvent>, value: u8, rs: bool) {
    let mode = if rs { 0x01 } else { 0x00 };
    pulse(out, (value & 0xF0) | mode);
    pulse(out, ((value << 4) & 0xF0) | mode);
}

/// Everything a sketch does between power-up and its first visible character:
/// `lcd.init()`, `lcd.backlight()`, then `lcd.print(text)`.
fn init_and_print(text: &str) -> Vec<I2cEvent> {
    let mut out = Vec::new();
    pulse(&mut out, 0x30);
    pulse(&mut out, 0x30);
    pulse(&mut out, 0x30);
    pulse(&mut out, 0x20);
    send(&mut out, 0x28, false); // function set: 4-bit, two lines
    send(&mut out, 0x0C, false); // display on, cursor off
    send(&mut out, 0x01, false); // clear
    send(&mut out, 0x06, false); // entry mode: increment
    // `backlight()` ors P3 into every byte from here on; the writes above
    // left it clear, which is why the panel starts dark.
    out.push(I2cEvent::Written(0x08));
    for b in text.bytes() {
        send(&mut out, b, true);
    }
    out
}

/// Put a transaction on the bus as a master wired to the two given nodes
/// would, and let the circuit take one step so the module consumes it.
fn drive(c: &mut Circuit, addr: u8, events: &[I2cEvent]) {
    let sda = c.node_at(POST_SDA.0, POST_SDA.1) as i32;
    let scl = c.node_at(POST_SCL.0, POST_SCL.1) as i32;
    let mut traffic = vec![I2cEvent::Addressed {
        addr,
        read: false,
        ack: true,
    }];
    traffic.extend_from_slice(events);
    traffic.push(I2cEvent::Stopped);
    c.sim.st.i2c.deliver(sda, scl, &traffic);
    c.run(1);
}

/// What the panel shows, as two 16-character lines.
fn panel(c: &Circuit, elm: usize) -> Vec<String> {
    let mut info = vec![String::new(); 8];
    c.sim.elms[elm].get_info(&mut info);
    // `get_info` puts the two lines in rows 3 and 4, bracketed.
    vec![
        info[3].trim_matches(|ch| ch == '[' || ch == ']').to_string(),
        info[4].trim_matches(|ch| ch == '[' || ch == ']').to_string(),
    ]
}

#[test]
fn a_powered_module_shows_what_the_bus_told_it_to() {
    let mut c = Circuit::new(&format!("{LCD}{SUPPLY}{BUS}"));
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    c.run_until_settled();

    // The supply is really there: this is what makes the panel light up, and
    // it is the load the module puts on the rail.
    assert_close(c.v(POST_VCC.0, POST_VCC.1), 5.0, 0.01, "VCC");

    drive(&mut c, 0x27, &init_and_print("Hello"));
    c.assert_clean();

    assert_eq!(panel(&c, lcd), vec!["Hello           ", "                "]);
}

#[test]
fn a_module_with_no_supply_stays_blank() {
    // Same traffic, no supply: the controller is not powered, so nothing it
    // is told takes effect. Forgetting VCC is common enough that showing a
    // dark panel is more useful than quietly working.
    let mut c = Circuit::new(&format!("{LCD}{BUS}"));
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    c.run_until_settled();

    drive(&mut c, 0x27, &init_and_print("Hello"));
    c.assert_clean();

    assert_eq!(panel(&c, lcd), vec!["                ", "                "]);

    let mut info = vec![String::new(); 8];
    c.sim.elms[lcd].get_info(&mut info);
    assert_eq!(info[2], "unpowered");
}

#[test]
fn only_the_address_the_module_is_set_to_reaches_it() {
    let mut c = Circuit::new(&format!("{LCD}{SUPPLY}{BUS}"));
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    c.run_until_settled();

    // The default module is a PCF8574 at 0x27. A sketch written for the 'A'
    // part addresses 0x3F and nothing answers — the single most common reason
    // a real one stays blank.
    drive(&mut c, ADDR_PCF8574A, &init_and_print("Hello"));
    c.assert_clean();
    assert_eq!(panel(&c, lcd), vec!["                ", "                "]);

    // The right address gets through.
    drive(&mut c, 0x27, &init_and_print("Hello"));
    assert_eq!(panel(&c, lcd)[0], "Hello           ");
}

#[test]
fn an_unwired_module_is_not_on_anyones_bus() {
    // No wires on SDA/SCL: the posts are their own nodes, so a master wired
    // anywhere else addresses a different bus entirely. This is the property
    // that keeps the transaction-level model honest — the wiring still
    // decides who can hear whom.
    let mut c = Circuit::new(&format!("{LCD}{SUPPLY}"));
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    c.run_until_settled();

    let sda = c.node_at(POST_SDA.0, POST_SDA.1) as i32;
    let scl = c.node_at(POST_SCL.0, POST_SCL.1) as i32;
    assert!(
        c.sim.st.i2c.snapshot(sda, scl).responds(0x27),
        "its own two posts are still a bus it sits on"
    );
    // Any other pair of nodes is not.
    let gnd = c.node_at(POST_GND.0, POST_GND.1) as i32;
    assert!(c.sim.st.i2c.snapshot(gnd, scl).is_empty());
    assert!(c.sim.st.i2c.snapshot(sda, gnd).is_empty());

    let _ = lcd;
}

#[test]
fn the_module_survives_the_save_reload_round_trip() {
    let mut c = Circuit::new(&format!("{LCD}{SUPPLY}{BUS}"));
    let lcd = c.elm(ElmKind::Lcd1602I2c);

    // The address is the only thing worth saving, and it has to come back:
    // a circuit that loads with the wrong one looks broken for no visible
    // reason.
    c.sim.elms[lcd].set_edit_value(
        0,
        &circuit_core::elm::EditInfo::choice("I2C address", vec![], 1),
        &mut Default::default(),
    );
    // The module's size is its own — `set_points` fixes it at 262×86 whatever
    // the drag was, exactly as the Uno does.
    let dumped = c.dump();
    assert!(
        dumped.contains(&format!("218 0 0 262 86 0 {}", ADDR_PCF8574A)),
        "the address is in the line: {dumped}"
    );

    c.reload();
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    c.run_until_settled();
    drive(&mut c, ADDR_PCF8574A, &init_and_print("Reloaded"));
    assert_eq!(panel(&c, lcd)[0], "Reloaded        ");
}

#[test]
fn changing_the_address_moves_the_module_on_the_bus() {
    // The bus is rebuilt every timestep from whoever attaches to it, so the
    // address the module answers to follows the edit within a step: the old
    // one stops answering rather than lingering as a phantom that still
    // acknowledges.
    let mut c = Circuit::new(&format!("{LCD}{SUPPLY}{BUS}"));
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    c.run_until_settled();
    let sda = c.node_at(POST_SDA.0, POST_SDA.1) as i32;
    let scl = c.node_at(POST_SCL.0, POST_SCL.1) as i32;
    assert!(c.sim.st.i2c.snapshot(sda, scl).responds(0x27));

    c.sim.elms[lcd].set_edit_value(
        0,
        &circuit_core::elm::EditInfo::choice("I2C address", vec![], 1),
        &mut Default::default(),
    );
    c.run(2);

    assert!(
        !c.sim.st.i2c.snapshot(sda, scl).responds(0x27),
        "the old address is off the bus"
    );
    assert!(c.sim.st.i2c.snapshot(sda, scl).responds(ADDR_PCF8574A));

    // And the traffic follows it: a sketch that was addressing 0x27 now talks
    // to nobody.
    drive(&mut c, 0x27, &init_and_print("Hello"));
    assert_eq!(panel(&c, lcd)[0], "                ");
    drive(&mut c, ADDR_PCF8574A, &init_and_print("Hello"));
    assert_eq!(panel(&c, lcd)[0], "Hello           ");
}

// ---------------------------------------------------------------------------
// The whole chain: a sketch, the Uno's TWI, the bus, the module
// ---------------------------------------------------------------------------

/// `lcd_i2c_uno.S.txt`, assembled by avr-gcc 7.3.0-atmel3.6.1-arduino7
/// (`avr-gcc -mmcu=atmega328p -nostartfiles -nodefaultlibs`). It drives the
/// TWI registers directly rather than through `Wire`, and the byte table it
/// clocks out is exactly what `LiquidCrystal_I2C` emits for
/// `init(); backlight(); print("Hi")` at address 0x27 — so the display sees a
/// real library's byte sequence without the test depending on that library
/// being installed.
const LCD_I2C_HEX: &str = include_str!("fixtures/lcd_i2c_uno.hex");

/// A Uno at (0, 0) with a module wired to it. The Uno's right-hand header
/// puts A4 at (176, 96) and A5 at (176, 112); the module is anchored so its
/// SDA and SCL posts land on those same two rows, which keeps both bus wires
/// horizontal. The supply is its own rail — the Uno's 5V pin is a passive
/// post that drives nothing, as the board's other examples show.
///
/// All four wires leave the module to the *left*, where its posts are. Taking
/// the supply out to the right instead would draw it straight across the
/// glass, which is how the first version of this test looked on screen.
fn uno_and_lcd() -> String {
    uno_and_lcd_with(LCD_I2C_HEX, 80)
}

fn uno_and_lcd_with(hex: &str, cycles_per_step: i64) -> String {
    let img = circuit_core::avr::parse_hex(hex).expect("the fixture parses");
    format!(
        "217 0 0 176 240 0 {cycles_per_step} {} {}\n\
         218 400 48 662 134 0 39\n\
         w 176 96 400 96 0\n\
         w 176 112 400 112 0\n\
         w 400 80 320 80 0\n\
         R 320 80 320 48 0 0 40 5 0 0 0.5\n\
         w 400 64 256 64 0\n\
         g 256 64 256 32 0\n",
        img.start,
        circuit_core::avr::b64_encode(&img.bytes)
    )
}

#[test]
fn a_sketch_prints_to_the_display_over_the_two_wire_bus() {
    let mut c = Circuit::new(&uno_and_lcd());
    let lcd = c.elm(ElmKind::Lcd1602I2c);

    // Each byte the sketch sends is one whole transaction: a START (one SCL
    // period of 160 cycles at the library's 100 kHz), the address byte and
    // the data byte at nine periods each (1440), and a STOP (160) — 3200
    // cycles, plus about 40 for the loop around it. The table is 49 bytes, so
    // the sketch runs for roughly 49 * 3240 = 159_000 cycles, which at the
    // default 80 cycles per timestep is about 1990 steps.
    c.run(2200);
    c.assert_clean();

    assert_eq!(
        panel(&c, lcd),
        vec!["Hi              ", "                "],
        "the sketch's two characters, through the TWI and onto the glass"
    );

    // The library turns the backlight on before printing, and that bit rode
    // in on the same port writes.
    let mut info = vec![String::new(); 8];
    c.sim.elms[lcd].get_info(&mut info);
    assert_eq!(info[2], "backlight on");
}

#[test]
fn the_same_sketch_shows_nothing_with_the_bus_unwired() {
    // The one property the transaction-level model has to keep: wiring still
    // decides who hears whom. Same sketch, same module, no bus wires.
    let unwired = uno_and_lcd()
        .replace("w 176 96 400 96 0\n", "")
        .replace("w 176 112 400 112 0\n", "");
    let mut c = Circuit::new(&unwired);
    let lcd = c.elm(ElmKind::Lcd1602I2c);

    c.run(2200);
    c.assert_clean();
    assert_eq!(panel(&c, lcd), vec!["                ", "                "]);
}

/// `liquidcrystal_i2c_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno`
/// 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7) against LiquidCrystal_I2C 2.0.0.
/// Unlike the byte table above this is the library itself: `init()`'s delays,
/// `createChar`, `setCursor`, `print`, all through the Arduino core's
/// interrupt-driven `Wire`, whose status codes the sketch also reports.
const LIQUIDCRYSTAL_I2C_HEX: &str = include_str!("fixtures/liquidcrystal_i2c_uno.hex");

#[test]
fn the_liquidcrystal_i2c_library_drives_the_module_through_wire() {
    // 65536 cycles per timestep is 4.096 ms of firmware time, the rate the
    // real blink test uses. It is also the opposite regime from the
    // byte-table test above: a transaction is about 3200 cycles, so one
    // timestep carries some twenty of them, where there a single transaction
    // spanned forty steps. Both have to reach the panel intact.
    const CYCLES: i64 = 65536;
    let mut c = Circuit::new(&uno_and_lcd_with(LIQUIDCRYSTAL_I2C_HEX, CYCLES));
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    let uno = c.elm(ElmKind::ArduinoUno);

    // `init()` waits delay(50) + delay(1000) before its first command: 1.05 s
    // is 16_800_000 cycles, 256.35 steps, and the C runtime and Serial.begin()
    // ahead of it only push the end later. After 256 steps (16_777_216 cycles)
    // the library has written the port nothing but its 0x00, so the
    // controller is still in its power-on state.
    c.run(256);
    let mut info = vec![String::new(); 8];
    c.sim.elms[lcd].get_info(&mut info);
    assert_eq!(
        info[2], "display off",
        "the library is still waiting out its power-up delay"
    );
    assert_eq!(panel(&c, lcd), vec!["                ", "                "]);

    // The rest is small by comparison: about 45 bytes to the panel at six
    // transactions each (roughly 0.9 M cycles), init's 4.5 + 4.5 + 0.15 ms
    // and clear/home's 2 + 2 ms (210_000 cycles), and five 9600-baud frames
    // (83_200) — some twenty more steps. Stepping it once showed exactly
    // that: display on at step 261, backlight at 263, the text arriving a few
    // characters per step from 267 to 276, and the console line finished at
    // 278. 400 in all leaves a wide margin.
    c.run(400 - 256);
    c.assert_clean();

    // Line 2 starts with CGRAM character 0, the heart, which the info text
    // shows as '.'; the glyph itself is `a_custom_character_comes_back_out_of_cgram`.
    assert_eq!(
        panel(&c, lcd),
        vec!["Hello, circuit! ", ". 27:0 3F:2     "],
        "0 is Wire's success for the module at 0x27, 2 its address NACK at 0x3F"
    );
    let mut info = vec![String::new(); 8];
    c.sim.elms[lcd].get_info(&mut info);
    assert_eq!(info[2], "backlight on", "backlight() ors 0x08 into every byte");

    let console = c.sim.elms[uno].take_serial().expect("the Uno has a console");
    assert_eq!(String::from_utf8(console).unwrap(), "0 2\r\n");
}

/// `liquidcrystal_i2c_2004_uno.ino.txt`, compiled like the 16×2 fixture above
/// (arduino-cli, `arduino:avr:uno` 1.8.8, LiquidCrystal_I2C 2.0.0) with the
/// library set up for 20 columns and 4 rows.
const LIQUIDCRYSTAL_I2C_2004_HEX: &str = include_str!("fixtures/liquidcrystal_i2c_2004_uno.hex");

#[test]
fn the_library_reaches_all_four_lines_of_a_20x4_module() {
    // The same board as the 16×2 test with the bigger module in its place.
    // Its header is the same four pins in the same place relative to the
    // anchor, so the same wires reach it.
    const CYCLES: i64 = 65536;
    let circuit = uno_and_lcd_with(LIQUIDCRYSTAL_I2C_2004_HEX, CYCLES)
        .replace("218 400 48 662 134 0 39", "219 400 48 710 174 0 39");
    let mut c = Circuit::new(&circuit);
    let lcd = c.elm(ElmKind::Lcd2004I2c);

    // init()'s power-up wait ends at step 256 as in the 16×2 test; the text
    // after it is some fifty characters at six transactions each. Stepped
    // once: the last character landed at step 278.
    c.run(400);
    c.assert_clean();

    let mut info = vec![String::new(); 10];
    c.sim.elms[lcd].get_info(&mut info);
    assert_eq!(info[0], "LCD 20x4 (I2C)");
    assert_eq!(info[2], "backlight on");
    // Lines three and four come from setCursor's 0x14 and 0x54, and "wrap"
    // printed three columns before the end of line two carries on at the
    // start of line four: on the controller they are one line.
    assert_eq!(
        info[3..7],
        [
            "[Hello, 20x4 panel!  ]",
            "[row 1            wra]",
            "[row 2               ]",
            "[p    row 3          ]",
        ]
    );
}

// ---------------------------------------------------------------------------
// The parallel-wired modules
// ---------------------------------------------------------------------------

/// A parallel LCD 16x2 at (0, 0): its sixteen header pins along the top edge
/// on a 16 pitch in the module's order — VSS, VDD, V0, RS, RW, E, D0..D7,
/// A, K — with ground and 5 V on the supply and backlight pins, and a logic
/// input on RS, RW, E and each data line (listed in that order).
fn parallel_bench(line: &str) -> String {
    let mut parts = vec![
        line.to_string(),
        "g 0 0 0 -16 0".to_string(),
        "R 16 0 16 -48 0 0 40 5 0 0 0.5".to_string(),
    ];
    for x in [48, 64, 80] {
        parts.push(format!("L {x} 0 {x} -48 0 0 false 5 0"));
    }
    for bit in 0..8 {
        let x = 96 + 16 * bit;
        parts.push(format!("L {x} 0 {x} -48 0 0 false 5 0"));
    }
    parts.push("R 224 0 224 -48 0 0 40 5 0 0 0.5".to_string());
    parts.push("g 240 0 240 -16 0".to_string());
    parts.join("\n")
}

/// Drive the bench's logic inputs the way a sketch drives the pins: RS and
/// the data lines first, then a pulse on E.
struct ParallelBus {
    levels: [bool; 11], // RS, RW, E, D0..D7 in `parallel_bench` order
}

impl ParallelBus {
    fn set(&mut self, c: &mut Circuit, input: usize, high: bool) {
        if self.levels[input] != high {
            let elm = c.elms(ElmKind::LogicInput)[input];
            assert!(circuit_core::editor::Editor::toggle_switch(&mut c.sim, elm));
            c.sim.analyze_circuit();
            c.run(1);
            self.levels[input] = high;
        }
    }

    fn write(&mut self, c: &mut Circuit, rs: bool, byte: u8) {
        self.set(c, 0, rs);
        for bit in 0..8 {
            self.set(c, 3 + bit, byte & (1 << bit) != 0);
        }
        self.set(c, 2, true);
        self.set(c, 2, false); // the controller latches on E's falling edge
    }
}

#[test]
fn a_parallel_module_latches_the_data_lines_on_es_falling_edge() {
    let mut c = Circuit::new(&parallel_bench("224 0 0 256 94 0"));
    assert!(c.sim.bad_connection_list.is_empty(), "{:?}", c.sim.bad_connection_list);
    c.run(2);
    let lcd = c.elm(ElmKind::Lcd1602);
    let mut bus = ParallelBus { levels: [false; 11] };

    // The 8-bit interface it powers up in: function set, display on, clear,
    // entry mode, then two characters.
    for cmd in [0x38, 0x0C, 0x01, 0x06] {
        bus.write(&mut c, false, cmd);
    }
    // A rising E with new data on the lines latches nothing yet.
    bus.set(&mut c, 0, true);
    for bit in 0..8 {
        bus.set(&mut c, 3 + bit, b'H' & (1 << bit) != 0);
    }
    bus.set(&mut c, 2, true);
    assert_eq!(panel(&c, lcd)[0], "                ");
    bus.set(&mut c, 2, false);
    assert_eq!(panel(&c, lcd)[0], "H               ", "0x48 on the falling edge");
    bus.write(&mut c, true, b'i');
    c.assert_clean();

    let mut info = vec![String::new(); 10];
    c.sim.elms[lcd].get_info(&mut info);
    assert_eq!(info[0], "LCD 16x2");
    assert_eq!(info[1], "8-bit interface");
    assert_eq!(info[2], "backlight on");
    assert_eq!(panel(&c, lcd), vec!["Hi              ", "                "]);
}

#[test]
fn a_parallel_module_with_no_supply_ignores_its_pins() {
    let unpowered =
        parallel_bench("224 0 0 256 94 0").replace("R 16 0 16 -48 0 0 40 5 0 0 0.5", "g 16 0 16 -16 0");
    let mut c = Circuit::new(&unpowered);
    c.run(2);
    let lcd = c.elm(ElmKind::Lcd1602);
    let mut bus = ParallelBus { levels: [false; 11] };
    for cmd in [0x38, 0x0C] {
        bus.write(&mut c, false, cmd);
    }
    bus.write(&mut c, true, b'H');
    let mut info = vec![String::new(); 10];
    c.sim.elms[lcd].get_info(&mut info);
    assert_eq!(info[2], "unpowered");
    assert_eq!(panel(&c, lcd)[0], "                ");
}

/// `lcd4bit_uno.ino.txt`, compiled by arduino-cli (`arduino:avr:uno` 1.8.8,
/// avr-gcc 7.3.0-atmel3.6.1-arduino7): the 4-bit protocol written out the way
/// `LiquidCrystal` sends it, with E strobed high for `delayMicroseconds(1)`.
const LCD4BIT_HEX: &str = include_str!("fixtures/lcd4bit_uno.hex");

/// A Uno running `hex` at 8000 cycles a step and a parallel module (`lcd`, a
/// line anchored at (-400, 0)) wired as the `LiquidCrystal` examples wire it —
/// RS D12, E D11, D4..D7 on D5..D2, RW to ground — through labelled nets, with
/// the board's line first in the file or the module's.
fn uno_with_parallel_lcd(hex: &str, lcd: &str, uno_first: bool) -> String {
    let img = circuit_core::avr::parse_hex(hex).expect("the fixture parses");
    let uno = format!(
        "217 0 0 176 240 0 8000 {} {}",
        img.start,
        circuit_core::avr::b64_encode(&img.bytes)
    );
    let mut parts = if uno_first {
        vec![uno, lcd.to_string()]
    } else {
        vec![lcd.to_string(), uno]
    };
    parts.extend([
        "R 400 0 440 0 0 0 40 5 0 0 0.5".to_string(),
        "207 400 0 400 16 0 VCC".to_string(),
        "g 400 64 400 80 0".to_string(),
        "207 400 64 400 48 0 GND".to_string(),
    ]);
    for (x, name) in [
        (-400, "GND"),
        (-384, "VCC"),
        (-352, "RS"),
        (-336, "GND"),
        (-320, "E"),
        (-240, "D4"),
        (-224, "D5"),
        (-208, "D6"),
        (-192, "D7"),
        (-176, "VCC"),
        (-160, "GND"),
    ] {
        parts.push(format!("207 {x} 0 {x} -16 0 {name}"));
    }
    for (y, name) in [(48, "D7"), (64, "D6"), (80, "D5"), (96, "D4"), (192, "E"), (208, "RS")] {
        parts.push(format!("207 0 {y} -16 {y} 0 {name}"));
    }
    parts.join("\n")
}

/// Every text line of a module's info rows, unbracketed.
fn lines(c: &Circuit, elm: usize, count: usize) -> Vec<String> {
    let mut info = vec![String::new(); 10];
    c.sim.elms[elm].get_info(&mut info);
    info[3..3 + count]
        .iter()
        .map(|l| l.trim_matches(|ch| ch == '[' || ch == ']').to_string())
        .collect()
}

#[test]
fn a_sketch_drives_a_parallel_module_through_one_microsecond_strobes() {
    // At 8000 cycles a step E is high for a few dozen cycles of each 8000:
    // the circuit's own voltage never sees it. The module hears every strobe
    // through the board's pin traces, whichever of the two comes first in the
    // file.
    for first_uno in [true, false] {
        let mut c = Circuit::new(&uno_with_parallel_lcd(
            LCD4BIT_HEX,
            "224 -400 0 -144 94 0",
            first_uno,
        ));
        assert!(c.sim.bad_connection_list.is_empty(), "{:?}", c.sim.bad_connection_list);
        let module = c.elm(ElmKind::Lcd1602);

        // setup() waits 50 ms (100 steps) and needs about 16 more to send
        // everything.
        c.run(200);
        c.assert_clean();
        let mut info = vec![String::new(); 10];
        c.sim.elms[module].get_info(&mut info);
        assert_eq!(info[1], "4-bit interface", "uno first: {first_uno}");
        assert_eq!(
            panel(&c, module),
            vec!["4-bit, E pulses ", "of about 1 us   "],
            "uno first: {first_uno}"
        );
    }
}

/// `liquidcrystal_1602_uno.ino.txt` and `liquidcrystal_2004_uno.ino.txt`,
/// compiled by arduino-cli (`arduino:avr:uno` 1.8.8, avr-gcc
/// 7.3.0-atmel3.6.1-arduino7) against LiquidCrystal 1.0.7.
const LIQUIDCRYSTAL_1602_HEX: &str = include_str!("fixtures/liquidcrystal_1602_uno.hex");
const LIQUIDCRYSTAL_2004_HEX: &str = include_str!("fixtures/liquidcrystal_2004_uno.hex");

#[test]
fn the_liquidcrystal_library_drives_both_parallel_modules() {
    // The library itself, not a transcription: its constructor already runs
    // `begin(16, 1)` before setup(), then setup's `begin` initialises the
    // panel again, each time through 0x3, 0x3, 0x3, 0x2 in the 8-bit
    // interface. Stepped once, the 16x2's text was complete at step 71 and
    // the 20x4's at step 79.
    let cases: [(&str, &str, ElmKind, &[&str]); 2] = [
        (
            LIQUIDCRYSTAL_1602_HEX,
            "224 -400 0 -144 94 0",
            ElmKind::Lcd1602,
            &["hello, world!   ", "LiquidCrystal   "],
        ),
        (
            LIQUIDCRYSTAL_2004_HEX,
            "225 -400 0 -118 134 0",
            ElmKind::Lcd2004,
            &[
                "LiquidCrystal       ",
                "on a 20x4 panel     ",
                "row 2               ",
                "row 3               ",
            ],
        ),
    ];
    for (hex, line, kind, expected) in cases {
        let mut c = Circuit::new(&uno_with_parallel_lcd(hex, line, true));
        let module = c.elm(kind);
        c.run(150);
        c.assert_clean();
        assert_eq!(lines(&c, module, expected.len()), expected, "{kind:?}");
    }
}

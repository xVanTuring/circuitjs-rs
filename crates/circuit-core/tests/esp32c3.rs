// SPDX-License-Identifier: GPL-2.0-or-later
//! End-to-end tests for the ESP32-C3 chip model, running real firmware.
//!
//! `fixtures/esp32c3/blink_serial.bin` is `blink_serial.ino.txt` compiled
//! by arduino-cli 1.5.1 for `esp32:esp32:esp32c3` (core 3.3.11: ESP-IDF
//! 5.5.5, riscv32-esp-elf-gcc 14.2.0) with the default board options — 4 MiB
//! QIO flash at 80 MHz, CPU at 160 MHz, "USB CDC On Boot" disabled so
//! `Serial` is UART0, the default partition scheme. `partitions.bin` is the
//! partition table the same build wrote. The flash is laid out the way
//! esptool writes it: the table at 0x8000, the application at 0x10000.
//!
//! These runs cover everything between reset and `loop()`: the ROM's
//! functions, ESP-IDF start-up (clocks, flash, heap, eFuse, interrupts),
//! FreeRTOS scheduling on the system timer, the UART driver, and GPIO.

use circuit_core::esp32c3::{Esp32c3, PadDrive, TICKS_PER_SECOND};

const BLINK_SERIAL: &[u8] = include_bytes!("fixtures/esp32c3/blink_serial.bin");
const PARTITIONS: &[u8] = include_bytes!("fixtures/esp32c3/partitions.bin");

const MS: u64 = TICKS_PER_SECOND / 1000;

fn flash_with(app: &[u8]) -> Vec<u8> {
    let mut flash = vec![0xFF; 0x1_0000 + app.len()];
    flash[0x8000..0x8000 + PARTITIONS.len()].copy_from_slice(PARTITIONS);
    flash[0x1_0000..].copy_from_slice(app);
    flash
}

fn boot(app: &[u8]) -> Esp32c3 {
    let mut soc = Esp32c3::new();
    soc.load_flash(&flash_with(app)).expect("the image boots");
    soc
}

/// Run `ms` milliseconds, collecting the console and GPIO8's changes.
fn run_blink(ms: u64) -> (String, Vec<(u64, PadDrive)>) {
    let mut soc = boot(BLINK_SERIAL);
    let mut console = Vec::new();
    let mut gpio8 = Vec::new();
    for _ in 0..ms {
        soc.run(MS);
        console.extend(soc.take_console());
        for c in soc.take_pad_changes() {
            if c.pad == 8 {
                gpio8.push((c.tick, c.drive));
            }
        }
        assert_eq!(soc.halt(), None);
    }
    (String::from_utf8(console).expect("console is text"), gpio8)
}

#[test]
fn the_sketch_greets_then_prints_its_uptime_once_a_second() {
    let (console, _) = run_blink(3_200);
    let lines: Vec<&str> = console.split("\r\n").collect();
    assert_eq!(lines[0], "hello from esp32-c3", "console: {console:?}");
    let uptimes: Vec<u64> = lines[1..4]
        .iter()
        .map(|l| l.parse().unwrap_or_else(|_| panic!("{l:?} in {console:?}")))
        .collect();
    // loop() is two delay(500)s, then the print: the first uptime is a
    // second plus the time it took to reach setup() (measured: 7 ms).
    assert!((1000..1050).contains(&uptimes[0]), "{uptimes:?}");
    assert_eq!(uptimes[1] - uptimes[0], 1000);
    // The Arduino core's loopTask calls yieldIfNecessary() after every
    // loop(): once more than 2000 ms have passed since it last did, it gives
    // up 5 FreeRTOS ticks (vTaskDelay(5)) so the idle task can run. The
    // second loop ends just past 2000 ms, so the third print comes 5 ms late.
    assert_eq!(uptimes[2] - uptimes[1], 1005);
}

#[test]
fn the_sketch_blinks_gpio8_every_half_second() {
    let (_, gpio8) = run_blink(2_600);
    // pinMode(8, OUTPUT) drives low, then HIGH/LOW alternate.
    let levels: Vec<PadDrive> = gpio8.iter().map(|(_, d)| *d).collect();
    assert_eq!(
        &levels[..6],
        &[
            PadDrive::Low,
            PadDrive::High,
            PadDrive::Low,
            PadDrive::High,
            PadDrive::Low,
            PadDrive::High
        ],
        "{gpio8:?}"
    );
    // delay(500) is 500 FreeRTOS ticks at 1 kHz, starting part-way through
    // one: 499 to 500 ms. The digitalWrite and print in between cost well
    // under a millisecond — except after the second loop, where the core's
    // yieldIfNecessary() adds 5 ticks (see the uptime test).
    let gaps: Vec<u64> = gpio8[1..6].windows(2).map(|p| p[1].0 - p[0].0).collect();
    for (k, gap) in gaps.iter().enumerate() {
        let expected = if k == 3 {
            504 * MS..506 * MS
        } else {
            499 * MS..501 * MS
        };
        assert!(expected.contains(gap), "gap {k}: {gap} ticks in {gpio8:?}");
    }
}

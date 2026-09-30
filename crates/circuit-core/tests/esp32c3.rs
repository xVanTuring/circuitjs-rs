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

mod harness;

use circuit_core::elm::esp32c3::Esp32c3Elm;
use circuit_core::elm::{Elm, ElmKind};
use circuit_core::esp32c3::{Esp32c3, PadDrive, TICKS_PER_SECOND};
use harness::*;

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

/// `fixtures/esp32c3/io.ino.txt`, built the same way: pulls, digitalRead, a
/// falling-edge interrupt on GPIO9, serial echo, and a boot counter kept in
/// NVS with `Preferences`.
const IO: &[u8] = include_bytes!("fixtures/esp32c3/io.bin");

/// Run `ms` milliseconds and return what the console printed meanwhile.
fn console_after(soc: &mut Esp32c3, ms: u64) -> String {
    let mut out = Vec::new();
    for _ in 0..ms {
        soc.run(MS);
        out.extend(soc.take_console());
        assert_eq!(soc.halt(), None);
    }
    String::from_utf8(out).expect("console is text")
}

#[test]
fn the_io_sketch_reads_pins_counts_interrupts_and_echoes() {
    let mut soc = boot(IO);
    assert_eq!(console_after(&mut soc, 200), "boots=1\n");
    // pinMode(9, INPUT_PULLUP) and pinMode(4, INPUT_PULLDOWN).
    assert_eq!(soc.pad_drive(9), PadDrive::PullUp);
    assert_eq!(soc.pad_drive(4), PadDrive::PullDown);
    assert_eq!(soc.pad_drive(8), PadDrive::Low);

    // GPIO9 sits high on its pull-up; GPIO4 is driven high from outside. The
    // loop copies GPIO4 to GPIO8 every 10 ms.
    soc.set_pad_levels(1 << 9 | 1 << 4);
    assert_eq!(console_after(&mut soc, 30), "");
    assert_eq!(soc.pad_drive(8), PadDrive::High);

    // A press: GPIO9 falls, the ISR counts it, the loop reports it.
    soc.set_pad_levels(1 << 4);
    assert_eq!(console_after(&mut soc, 30), "presses=1\n");
    // Letting go is a rising edge, which the FALLING interrupt ignores.
    soc.set_pad_levels(1 << 9 | 1 << 4);
    assert_eq!(console_after(&mut soc, 30), "");
    soc.set_pad_levels(1 << 4);
    assert_eq!(console_after(&mut soc, 30), "presses=2\n");

    // Serial input arrives through UART0's receiver.
    soc.console_input(b"hi");
    assert_eq!(console_after(&mut soc, 30), "echo=h\necho=i\n");

    soc.set_pad_levels(0);
    assert_eq!(console_after(&mut soc, 30), "");
    assert_eq!(soc.pad_drive(8), PadDrive::Low);
}

/// `fixtures/esp32c3/usb_cdc.ino.txt`, built with "USB CDC On Boot" enabled
/// (`-b esp32:esp32:esp32c3:CDCOnBoot=cdc`): `Serial` is Arduino's `HWCDC` on
/// the chip's USB Serial/JTAG port.
const USB_CDC: &[u8] = include_bytes!("fixtures/esp32c3/usb_cdc.bin");

#[test]
fn with_usb_cdc_on_boot_serial_is_the_usb_port() {
    let mut soc = boot(USB_CDC);
    // `while (!Serial)` gets past once the host's start-of-frame marks have
    // been seen; the 300-digit line is longer than a packet and than HWCDC's
    // 256-byte buffer, so it only comes out whole if writes wait for the
    // host. The line on UART0 is not the console's.
    let digits = "0123456789".repeat(30);
    assert_eq!(
        console_after(&mut soc, 200),
        format!("usb hello\r\n{digits}\r\n")
    );
    assert!(soc.console_on_usb());
    // What is typed goes to the USB port.
    soc.console_input(b"hi");
    assert_eq!(console_after(&mut soc, 30), "echo=h\necho=i\n");
}

#[test]
fn a_counter_in_nvs_survives_a_restart() {
    let mut soc = boot(IO);
    assert_eq!(console_after(&mut soc, 200), "boots=1\n");
    // Power-on keeps what the sketch wrote to flash.
    soc.boot().expect("still boots");
    assert_eq!(console_after(&mut soc, 200), "boots=2\n");
    soc.boot().expect("still boots");
    assert_eq!(console_after(&mut soc, 200), "boots=3\n");
}

/// `fixtures/esp32c3/analog.ino.txt`, built the same way: `analogWrite` on
/// GPIO3, a hardware fade with a completion interrupt on GPIO5,
/// `analogRead`/`analogReadMilliVolts` on GPIO2, and the chip's identity.
const ANALOG: &[u8] = include_bytes!("fixtures/esp32c3/analog.bin");

/// GPIO`pad`'s changes in the next `ms` milliseconds, as (tick, high).
fn pad_edges(soc: &mut Esp32c3, pad: usize, ms: u64) -> Vec<(u64, bool)> {
    let mut edges = Vec::new();
    for _ in 0..ms {
        soc.run(MS);
        for c in soc.take_pad_changes() {
            if c.pad == pad {
                edges.push((c.tick, c.drive == PadDrive::High));
            }
        }
    }
    edges
}

#[test]
fn the_analog_sketch_reads_volts_and_writes_pwm() {
    let mut soc = Esp32c3::new();
    soc.set_pad_voltages([0.0, 0.0, 1.8, 0.0, 0.0, 0.0]);
    soc.load_flash(&flash_with(ANALOG))
        .expect("the image boots");
    // The fuses: revision v0.4, and the MAC 02:C3:00:00:00:01, which
    // getEfuseMac() packs into an integer first byte lowest.
    let first = console_after(&mut soc, 60);
    // 1.8 V at 12 dB. The model ADC bends its straight line the way ESP-IDF's
    // curve correction expects (the atten-3 polynomial from
    // `curve_fitting_coefficients.c`): it reads the line at 1812.38 mV, where
    // the bend is 12.38 mV, so round(1812.38 / 2500 * 4095) = 2969. ESP-IDF
    // turns that into millivolts with the eFuse reference point —
    // 2969 * floor(65536 * 1370 / 2244) >> 16 = 1812 — and subtracts its
    // correction, 13 mV at 1812 mV (each term rounded down): 1799.
    assert_eq!(first, "ESP32-C3 rev 4 mac 01000000c302\nraw=2969 mv=1799\n");

    // analogWrite(3, 64): 1 kHz from the 40 MHz crystal, 64/256 high.
    soc.take_pad_changes();
    let edges = pad_edges(&mut soc, 3, 5);
    let rises: Vec<u64> = edges.iter().filter(|e| e.1).map(|e| e.0).collect();
    assert!(rises.len() >= 4, "{edges:?}");
    for pair in rises.windows(2) {
        assert_eq!(pair[1] - pair[0], TICKS_PER_SECOND / 1000);
    }
    for pair in edges.windows(2) {
        if pair[0].1 && !pair[1].1 {
            assert_eq!(pair[1].0 - pair[0].0, TICKS_PER_SECOND / 4000);
        }
    }

    // The fade reaches full scale and its interrupt reports it.
    let later = console_after(&mut soc, 300);
    assert!(later.contains("faded duty=1024\n"), "{later:?}");
    assert_eq!(
        soc.pad_drive(5),
        PadDrive::High,
        "full duty holds the pad high"
    );

    // 0.5 V: low in the range the bend is -6.00 mV, so the line is read at
    // 494.00 mV, round(809.17) = 809. ESP-IDF puts 809 at 493 mV and its
    // correction there is -6 mV: 499.
    soc.set_pad_voltages([0.0, 0.0, 0.5, 0.0, 0.0, 0.0]);
    let low = console_after(&mut soc, 100);
    assert_eq!(low, "raw=809 mv=499\n");
}

/// `fixtures/esp32c3/rgb.ino.txt`, built the same way: `LED_BUILTIN`, which
/// the core's ESP32-C3 variant makes the on-board WS2812 on GPIO8, switched
/// with `digitalWrite`, and `rgbLedWrite` — both through RMT.
const RGB: &[u8] = include_bytes!("fixtures/esp32c3/rgb.bin");

#[test]
fn led_builtin_is_the_rgb_led_driven_through_rmt() {
    let mut soc = boot(RGB);
    let mut led = circuit_core::elm::neopixel::Ws2812Chain::new(1);
    let mut console = String::new();
    let mut highs = Vec::new();
    let mut rose = None;
    let mut seen = Vec::new();
    for _ in 0..700 {
        soc.run(MS);
        console.push_str(&String::from_utf8(soc.take_console()).unwrap());
        for c in soc.take_pad_changes().into_iter().filter(|c| c.pad == 8) {
            let high = c.drive == PadDrive::High;
            led.edge(c.tick, high, TICKS_PER_SECOND);
            match (high, rose) {
                (true, None) => rose = Some(c.tick),
                (false, Some(r)) => {
                    highs.push(c.tick - r);
                    rose = None;
                }
                _ => {}
            }
        }
        led.settle(soc.bus.now, TICKS_PER_SECOND);
        if seen.last() != Some(&led.pixel(0)) {
            seen.push(led.pixel(0));
        }
    }
    assert!(
        console.starts_with("on\r\ncolour\r\noff\r\non\r\n"),
        "{console:?}"
    );
    // digitalWrite(LED_BUILTIN, HIGH) is all three channels at the core's
    // RGB_BRIGHTNESS, 64; then the colour; then off; then on again.
    assert_eq!(
        seen,
        vec![
            None,
            Some((64, 64, 64)),
            Some((10, 20, 30)),
            Some((0, 0, 0)),
            Some((64, 64, 64))
        ]
    );
    // rmtInit(…, 10_000_000): 100 ns channel ticks, and the core's bit
    // encoding is 4 ticks high for a 0 and 8 for a 1 — 400 and 800 ns, which
    // are 64 and 128 simulator ticks.
    assert!(highs.iter().all(|&h| h == 64 || h == 128), "{highs:?}");
    assert_eq!(highs.len(), 4 * 24);
}

/// `fixtures/esp32c3/restart.ino.txt`, built the same way: two
/// `ESP.restart()`s, then a load from address 0, with a counter in
/// `RTC_NOINIT_ATTR` memory.
const RESTART: &[u8] = include_bytes!("fixtures/esp32c3/restart.bin");

#[test]
fn restarts_and_a_panic_reboot_the_chip_and_keep_rtc_memory() {
    let mut soc = boot(RESTART);
    let console = console_after(&mut soc, 600);
    let lines: Vec<&str> = console.lines().collect();
    // esp_reset_reason(): ESP_RST_POWERON 1, ESP_RST_SW 3, ESP_RST_PANIC 4
    // (`esp_system.h`). The counter lives in RTC fast memory that start-up
    // does not clear, so only the power-on zeroes it.
    assert_eq!(
        &lines[..3],
        [
            "reason=1 restarts=0",
            "reason=3 restarts=1",
            "reason=3 restarts=2"
        ]
    );
    assert_eq!(
        lines[3],
        "Guru Meditation Error: Core  0 panic'ed (Load access fault). Exception was unhandled."
    );
    // mcause 5 is a load access fault; mtval is the address, 0.
    assert!(
        console.contains("MCAUSE  : 0x00000005  MTVAL   : 0x00000000"),
        "{console}"
    );
    // The whole report is out before the reset, down to its last line.
    let rebooting = lines
        .iter()
        .position(|l| *l == "Rebooting...")
        .expect("the report ends");
    assert_eq!(lines[rebooting + 1..], ["reason=4 restarts=3"]);
    // ESP-IDF restarts with the ROM's software_reset_cpu every time:
    // RTC_SW_CPU_RESET, 12 (`rom/rtc.h`).
    let reasons: Vec<u32> = soc.resets().iter().map(|r| r.1).collect();
    assert_eq!(reasons, [12, 12, 12]);
}

/// `fixtures/esp32c3/wdt.ino.txt`, built the same way: a spin with
/// interrupts off, then, after the reset, a spin in a task subscribed to the
/// task watchdog with a 300 ms timeout.
const WDT: &[u8] = include_bytes!("fixtures/esp32c3/wdt.bin");

#[test]
fn both_watchdogs_end_a_spin_with_a_panic_and_a_reset() {
    let mut soc = boot(WDT);
    let console = console_after(&mut soc, 1_100);
    let reasons: Vec<&str> = console
        .lines()
        .filter(|l| l.starts_with("reason="))
        .collect();
    // esp_reset_reason(): ESP_RST_POWERON 1, ESP_RST_INT_WDT 5,
    // ESP_RST_TASK_WDT 6 (`esp_system.h`).
    assert_eq!(
        reasons,
        ["reason=1 stage=0", "reason=5 stage=1", "reason=6 stage=2"]
    );
    assert!(
        console
            .contains("Guru Meditation Error: Core  0 panic'ed (Interrupt wdt timeout on CPU0)."),
        "{console}"
    );
    assert!(
        console.contains("task_wdt:  - loopTask (CPU 0)"),
        "{console}"
    );
    // The interrupt watchdog is 300 ms and its panic stage fires at the
    // first timeout; the spin starts about 55 ms after power-on.
    let resets = soc.resets();
    assert_eq!(resets.len(), 2);
    let first_ms = resets[0].0 / MS;
    assert!((350..700).contains(&first_ms), "{resets:?}");
    // The task watchdog: 300 ms after the task subscribed, which is a little
    // after the reboot's own start-up.
    let gap_ms = (resets[1].0 - resets[0].0) / MS;
    assert!((300..400).contains(&gap_ms), "{resets:?}");
}

/// `fixtures/esp32c3/cycles.ino.txt`, built the same way: the CPU cycle
/// counter next to the system timer, after a power-on and again after
/// `ESP.restart()`.
const CYCLES: &[u8] = include_bytes!("fixtures/esp32c3/cycles.bin");

#[test]
fn the_cycle_counter_reads_160_mhz_cycles_since_the_reset() {
    let mut soc = boot(CYCLES);
    let console = console_after(&mut soc, 100);
    let field = |line: &str, name: &str| -> Option<u64> {
        line.split(' ')
            .find_map(|f| f.strip_prefix(name))
            .and_then(|v| v.parse().ok())
    };
    let readings: Vec<(u64, u64)> = console
        .lines()
        .filter_map(|l| Some((field(l, "us=")?, field(l, "cycles=")?)))
        .collect();
    assert_eq!(readings.len(), 2, "{console}");
    // ESP-IDF multiplies the count by 160 / 80 when it moves the CPU off the
    // bootloader's 80 MHz, which comes out right only if the counter counted
    // 80 MHz cycles until then. From the reset on, a microsecond is then 160
    // cycles. The sketch reads the timer a few instructions before the
    // counter; after the restart its timer figure also takes in the restart
    // itself, from the sketch's last timer read to the reset. Half a
    // millisecond (80 000 cycles) covers both. Counting the start-up in
    // 160 MHz cycles and then letting ESP-IDF multiply it as well puts the
    // count milliseconds ahead.
    for (us, cycles) in readings {
        assert!(
            cycles.abs_diff(us * 160) < 80_000,
            "us={us} cycles={cycles}"
        );
    }
}

// ---------------------------------------------------------------------------
// The board in a circuit
// ---------------------------------------------------------------------------

/// Half a millisecond of firmware per 5 µs timestep: the board runs a
/// hundred times slower than the circuit's clock, which keeps these tests to
/// a few thousand steps. The pin timing the firmware sees is unchanged.
const TICKS_PER_STEP: u64 = 80_000;

/// The board line anchored at (0, 0), carrying `app` as an uploaded
/// application image.
fn board_line(app: &[u8]) -> String {
    let mut e = Esp32c3Elm::new(0, 0);
    e.ticks_per_step = TICKS_PER_STEP as i64;
    e.load_firmware_bin(app).expect("the application boots");
    e.dump()
}

/// J3 pin 6, IO8, is the right-hand column's sixth post: (144, 96) for an
/// anchor at (0, 0). A 10 kΩ load takes it to ground.
const IO8: (i32, i32) = (144, 96);

fn blink_circuit() -> Circuit {
    let body = format!(
        "{}\n{}\n{}\n",
        board_line(BLINK_SERIAL),
        res(IO8, (176, 96), 10_000.0),
        gnd((176, 96))
    );
    Circuit::new(&body)
}

#[test]
fn an_empty_board_sits_quietly_in_a_circuit() {
    let body = format!(
        "231 0 0 144 256 0 800 -\n{}\n{}\n",
        res(IO8, (176, 96), 10_000.0),
        gnd((176, 96))
    );
    let mut c = Circuit::new(&body);
    c.run(20);
    c.assert_clean();
    let b = c.elm(ElmKind::Esp32c3DevKit);
    assert!(c.sim.elms[b].firmware_info().is_none());
    assert_close(c.v(IO8.0, IO8.1), 0.0, 1e-6, "a released pad reads zero");
}

#[test]
fn the_board_blinks_io8_into_its_load() {
    let mut c = blink_circuit();
    // Sample IO8 once a step; each step is 0.5 ms of firmware.
    let mut edges = Vec::new();
    let mut high = false;
    for step in 0..5_600u32 {
        c.run(1);
        let v = c.v(IO8.0, IO8.1);
        if (v > 1.65) != high {
            high = !high;
            edges.push((step, high, v));
        }
    }
    c.assert_clean();
    assert!(edges.len() >= 5, "{edges:?}");
    // A driven pad is 3.3 V through 1 Ω into 10 kΩ.
    let (_, _, v_high) = edges[0];
    assert_close(v_high, 3.3 * 10_000.0 / 10_001.0, 1e-6, "high level");
    // 500 ms is 1000 steps; the pad changes within a step of it.
    for (k, pair) in edges.windows(2).take(3).enumerate() {
        let gap = pair[1].0 - pair[0].0;
        assert!(
            (999..=1001).contains(&gap),
            "gap {k}: {gap} steps in {edges:?}"
        );
    }
}

#[test]
fn the_board_hands_its_console_to_the_host() {
    let mut c = blink_circuit();
    // 1.1 s of firmware: the greeting and the first uptime.
    c.run(2_200);
    let b = c.elm(ElmKind::Esp32c3DevKit);
    let out = c.sim.elms[b]
        .take_serial()
        .expect("the board has a console");
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("hello from esp32-c3\r\n10"), "{text:?}");
    assert_eq!(c.sim.elms[b].take_serial().unwrap(), b"", "drained");
    let info = c.sim.elms[b].firmware_info().unwrap();
    assert!(info.contains("KiB flash"), "{info}");
}

#[test]
fn the_board_console_follows_serial_onto_usb() {
    let mut c = Circuit::new(&board_line(USB_CDC));
    let b = c.elm(ElmKind::Esp32c3DevKit);
    let usb_line = |c: &Circuit| {
        let mut info = vec![String::new(); 8];
        c.sim.elms[b].get_info(&mut info);
        info[5].clone()
    };
    assert_eq!(usb_line(&c), "", "UART0 until the sketch opens Serial");
    // 100 ms of firmware.
    c.run(200);
    let out = c.sim.elms[b].take_serial().unwrap();
    assert!(out.starts_with(b"usb hello\r\n"), "{out:?}");
    assert_eq!(usb_line(&c), "serial console: USB Serial/JTAG");
    let info = c.sim.elms[b].firmware_info().unwrap();
    assert!(info.ends_with(", serial on USB"), "{info}");
    c.sim.elms[b].serial_input(b"z");
    c.run(40);
    assert_eq!(c.sim.elms[b].take_serial().unwrap(), b"echo=z\n");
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
    c.reload();
    c.run(2_200);
    let b = c.elm(ElmKind::Esp32c3DevKit);
    let out = String::from_utf8(c.sim.elms[b].take_serial().unwrap()).unwrap();
    assert!(out.starts_with("hello from esp32-c3"), "{out:?}");
}

#[test]
fn the_board_reads_a_divider_on_io2() {
    // IO2 is J1 pin 4: (0, 64). Two 10 kΩ resistors split a 3.3 V source.
    let body = join(&[
        board_line(ANALOG),
        vsrc((-96, 128), (-96, 32), 3.3),
        gnd((-96, 128)),
        res((-96, 32), (-48, 32), 10_000.0),
        wire((-48, 32), (-48, 64)),
        wire((-48, 64), (0, 64)),
        res((-48, 64), (-48, 128), 10_000.0),
        gnd((-48, 128)),
    ]);
    let mut c = Circuit::new(&body);
    // 150 ms of firmware: the identity line and the first reading.
    c.run(300);
    c.assert_clean();
    let b = c.elm(ElmKind::Esp32c3DevKit);
    let out = String::from_utf8(c.sim.elms[b].take_serial().unwrap()).unwrap();
    let reading = out
        .lines()
        .find(|l| l.starts_with("raw="))
        .unwrap_or_else(|| panic!("no reading in {out:?}"));
    // The released pad loads the divider with 100 MΩ: 1.64992 V. The bend
    // there is 8.34 mV, so the line is read at 1658.26 mV, 2716.2 of 4095
    // over 2.5 V. ESP-IDF puts 2716 at 1658 mV and corrects it by 8 mV (see
    // the analog sketch test).
    assert_eq!(reading, "raw=2716 mv=1650");
}

/// `fixtures/esp32c3/i2c.ino.txt`, built the same way: `Wire` on the core's
/// default pins scans the bus, sends a PCF8574-backed display the bytes
/// `LiquidCrystal_I2C` sends for `init(); backlight(); print("Hi")`, and
/// reads the expander's port back.
const I2C: &[u8] = include_bytes!("fixtures/esp32c3/i2c.bin");

/// The board at (0, 0) and an LCD1602 I²C module (address 0x27) anchored at
/// (400, 48), whose GND, VCC, SDA and SCL posts sit at x = 400 on rows 64,
/// 80, 96 and 112. SDA is IO8, (144, 96), straight across. SCL is IO9,
/// (144, 80), which is above SDA on the board and below it on the module,
/// so its wire dips under the SDA wire (crossing wires do not connect). The
/// module has its own 5 V rail.
fn board_and_lcd(bus: bool) -> String {
    let mut parts = vec![
        board_line(I2C),
        "218 400 48 662 134 0 39".to_string(),
        wire((400, 80), (320, 80)),
        "R 320 80 320 48 0 0 40 5 0 0 0.5".to_string(),
        wire((400, 64), (256, 64)),
        gnd((256, 64)),
    ];
    if bus {
        parts.extend([
            wire((144, 96), (400, 96)),
            wire((144, 80), (224, 80)),
            wire((224, 80), (224, 128)),
            wire((224, 128), (380, 128)),
            wire((380, 128), (380, 112)),
            wire((380, 112), (400, 112)),
        ]);
    }
    join(&parts)
}

#[test]
fn wire_finds_the_display_and_prints_on_it() {
    let mut c = Circuit::new(&board_and_lcd(true));
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    // 400 ms of firmware: boot, 126 probes and 49 one-byte transfers at
    // 100 kHz (about 20 SCL periods, 0.2 ms, each), and the read.
    c.run(800);
    c.assert_clean();
    let b = c.elm(ElmKind::Esp32c3DevKit);
    let out = String::from_utf8(c.sim.elms[b].take_serial().unwrap()).unwrap();
    // The expander reads back as its port, which the display holds at the
    // last byte written; the bus hands a read the value from the step
    // before, which by then is that same byte.
    assert_eq!(out, "found: 27\r\ngot=1 port=99\n");
    assert_eq!(panel(&c, lcd), vec!["Hi              ", "                "]);
}

#[test]
fn with_the_bus_unwired_wire_finds_nothing() {
    let mut c = Circuit::new(&board_and_lcd(false));
    let lcd = c.elm(ElmKind::Lcd1602I2c);
    c.run(800);
    c.assert_clean();
    let b = c.elm(ElmKind::Esp32c3DevKit);
    let out = String::from_utf8(c.sim.elms[b].take_serial().unwrap()).unwrap();
    assert_eq!(out, "found:\r\ngot=0 port=00\n");
    assert_eq!(panel(&c, lcd), vec!["                ", "                "]);
}

#[test]
fn the_board_shows_its_rgb_led() {
    let mut c = Circuit::new(&board_line(RGB));
    let b = c.elm(ElmKind::Esp32c3DevKit);
    let led = |c: &Circuit| {
        let mut info = vec![String::new(); 8];
        c.sim.elms[b].get_info(&mut info);
        info[4].clone()
    };
    assert_eq!(led(&c), "", "nothing latched yet");
    // Boot and the first digitalWrite: well inside 100 ms, and the colour
    // write comes 200 ms after it.
    c.run(200);
    assert_eq!(led(&c), "RGB LED: 64 64 64");
    c.run(400);
    assert_eq!(led(&c), "RGB LED: 10 20 30");
}

#[test]
fn holding_rst_low_stops_the_board() {
    // RST is J1 pin 7: (0, 112). A 1 Ω resistor to ground holds it low.
    let body = format!(
        "{}\n{}\n{}\n",
        board_line(BLINK_SERIAL),
        res((0, 112), (-32, 112), 1.0),
        gnd((-32, 112)),
    );
    let mut c = Circuit::new(&body);
    c.run(2_200);
    let b = c.elm(ElmKind::Esp32c3DevKit);
    assert!(c.v(0, 112) < 0.1, "RST pulled low: {}", c.v(0, 112));
    assert_eq!(c.sim.elms[b].take_serial().unwrap(), b"", "held in reset");
}

// ---------------------------------------------------------------------------
// ESP32-C3 Super Mini
// ---------------------------------------------------------------------------

/// `fixtures/esp32c3/super_mini.ino.txt`, compiled for
/// `esp32:esp32:nologo_esp32c3_super_mini` (core 3.3.11, the board
/// definition's defaults: "USB CDC On Boot" on, so `Serial` is the chip's
/// USB port; `LED_BUILTIN` is GPIO8, lit low). Same partition table.
const SUPER_MINI: &[u8] = include_bytes!("fixtures/esp32c3/super_mini.bin");

/// A Super Mini at (0, 0) running `app`, `TICKS_PER_STEP` a step.
fn super_mini_line(app: &[u8]) -> String {
    let mut e = Esp32c3Elm::new_board(&circuit_core::elm::esp32c3::SUPER_MINI, 0, 0);
    e.ticks_per_step = TICKS_PER_STEP as i64;
    e.load_firmware_bin(app).expect("the application boots");
    e.dump()
}

fn super_mini_info(c: &Circuit) -> Vec<String> {
    let mut info = vec![String::new(); 10];
    c.sim.elms[c.elm(ElmKind::Esp32c3SuperMini)].get_info(&mut info);
    info
}

#[test]
fn the_super_mini_prints_on_usb_and_blinks_its_active_low_led() {
    let mut c = Circuit::new(&super_mini_line(SUPER_MINI));
    let b = c.elm(ElmKind::Esp32c3SuperMini);
    assert_eq!(super_mini_info(&c)[0], "ESP32-C3 Super Mini");
    // 400 ms of firmware: start-up and two whole blinks of 200 ms.
    let mut out = Vec::new();
    let mut lit = Vec::new();
    for _ in 0..800 {
        c.run(1);
        out.extend(c.sim.elms[b].take_serial().unwrap());
        let now = super_mini_info(&c)[4].clone();
        if lit.last() != Some(&now) {
            lit.push(now);
        }
    }
    let text = String::from_utf8(out).unwrap();
    // The first read comes in the step setup() turned the pull-up on, and a
    // pad reads the voltage the last step solved: 0 V until then. From the
    // next step on the pull-up holds the open pin high.
    assert!(
        text.starts_with("on 0\r\noff\r\non 1\r\noff\r\n"),
        "{text:?}"
    );
    assert_eq!(super_mini_info(&c)[5], "serial console: USB Serial/JTAG");
    // Driven high in setup(), then low and high by turns.
    assert_eq!(lit[..4], ["LED: off", "LED: on", "LED: off", "LED: on"]);
}

#[test]
fn the_super_mini_reads_its_header_pins() {
    // IO3 is the left column's fifth post: (0, 80). Ground it through 1 Ω.
    let body = join(&[
        super_mini_line(SUPER_MINI),
        res((0, 80), (-32, 80), 1.0),
        gnd((-32, 80)),
    ]);
    let mut c = Circuit::new(&body);
    assert!(c.sim.bad_connection_list.is_empty());
    let b = c.elm(ElmKind::Esp32c3SuperMini);
    c.run(300);
    let text = String::from_utf8(c.sim.elms[b].take_serial().unwrap()).unwrap();
    assert!(text.starts_with("on 0\r\n"), "{text:?}");
    // GPIO8 on the right column's fourth post, (112, 64), is driven.
    assert!(c.v(112, 64) < 0.1 || c.v(112, 64) > 3.2, "{}", c.v(112, 64));
}

#[test]
fn the_super_mini_survives_save_and_reload() {
    let line = super_mini_line(SUPER_MINI);
    let mut c = Circuit::new(&line);
    assert!(c.dump().contains(&line), "{}", c.dump());
    c.reload();
    assert_eq!(c.elm(ElmKind::Esp32c3SuperMini), 0);
    // 300 ms of firmware.
    c.run(600);
    let out = c.sim.elms[0].take_serial().unwrap();
    assert!(out.starts_with(b"on 0\r\noff\r\non 1\r\n"), "{out:?}");
}

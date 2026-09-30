// SPDX-License-Identifier: GPL-2.0-or-later
//! Chip-level tests: the bootrom's start, boot2, and real firmware.

use super::*;

fn blink() -> Rp2040 {
    let file = include_bytes!("../../tests/fixtures/rp2040/blink.uf2");
    let flash = uf2::flash_from_upload(file).unwrap();
    let mut chip = Rp2040::new();
    chip.load_flash(&flash).unwrap();
    chip
}

#[test]
fn power_on_enters_boot2_from_sram_with_lr_zero() {
    let chip = blink();
    assert_eq!(chip.core.pc(), rom::BOOT2_SRAM);
    assert_eq!(chip.core.r[14], 0);
    assert_eq!(chip.core.r[13], rom::BOOTROM_STACK);
    assert_eq!(chip.halt(), None);
}

#[test]
fn erased_flash_does_not_boot() {
    let mut chip = Rp2040::new();
    assert_eq!(chip.load_flash(&[]), Err(Halt::NoBootableImage));
    let mut bad = include_bytes!("../../tests/fixtures/rp2040/blink.uf2").to_vec();
    bad[32 + 10] ^= 1; // a bit of boot2 in the first block's payload
    let flash = uf2::flash_from_upload(&bad).unwrap();
    assert_eq!(chip.load_flash(&flash), Err(Halt::NoBootableImage));
}

#[test]
fn boot2_hands_over_to_the_vector_table_in_flash() {
    let mut chip = blink();
    // boot2 is a few hundred instructions at the ring oscillator's pace.
    for _ in 0..10_000 {
        if chip.core.pc() >> 24 == 0x10 {
            break;
        }
        chip.run(1);
    }
    assert_eq!(chip.core.pc() >> 24, 0x10, "now executing from flash");
    // boot2 left VTOR on the application's table and MSP from its first word.
    let vtor = chip.bus.flash[0x100..0x104].to_vec();
    assert_eq!(
        u32::from_le_bytes(vtor.try_into().unwrap()),
        chip.core.msp()
    );
}

/// Run until `ms` milliseconds of chip time have passed.
fn run_ms(chip: &mut Rp2040, ms: u64) {
    while chip.bus.micros() < ms * 1000 && chip.halt().is_none() {
        chip.run(100_000);
    }
}

/// The times, in microseconds, at which `pin` went high or low.
fn edges(changes: &[PadChange], pin: usize, hz: u64) -> Vec<(u64, PadDrive)> {
    changes
        .iter()
        .filter(|c| c.pad == pin && matches!(c.drive, PadDrive::High | PadDrive::Low))
        .map(|c| (c.tick * 1_000_000 / hz, c.drive))
        .collect()
}

#[test]
fn blink_runs_at_200_mhz_and_toggles_every_100_ms() {
    let mut chip = blink();
    run_ms(&mut chip, 450);
    assert_eq!(chip.halt(), None);
    // arduino-pico's main() raises clk_sys to its default F_CPU of 200 MHz.
    assert_eq!(chip.clk_sys_hz(), 200_000_000);
    let changes = chip.take_pad_changes();
    // Cycle stamps are only convertible at one rate; the edges all come
    // after the switch to 200 MHz, so measure them from the first one.
    let led = edges(&changes, 25, 200_000_000);
    let gp15 = edges(&changes, 15, 200_000_000);
    let levels: Vec<PadDrive> = led.iter().map(|e| e.1).collect();
    // pinMode(OUTPUT) drives low, then HIGH, and delay(100) between toggles.
    assert_eq!(
        levels,
        [
            PadDrive::Low,
            PadDrive::High,
            PadDrive::Low,
            PadDrive::High,
            PadDrive::Low,
            PadDrive::High
        ]
    );
    for w in led[1..].windows(2) {
        let dt = w[1].0 - w[0].0;
        // 100 ms of delay plus the few microseconds of the loop body.
        assert!((100_000..100_010).contains(&dt), "{dt} µs between edges");
    }
    // GP15 follows a digitalWrite later, within a microsecond.
    assert_eq!(gp15.len(), led.len());
    assert!(gp15[1].0 - led[1].0 <= 1);
}

#[test]
fn the_default_usb_stack_does_not_hold_up_the_sketch() {
    let file = include_bytes!("../../tests/fixtures/rp2040/blink_usb.bin");
    let mut chip = Rp2040::new();
    chip.load_flash(file).unwrap();
    run_ms(&mut chip, 250);
    assert_eq!(chip.halt(), None);
    let changes = chip.take_pad_changes();
    assert!(edges(&changes, 25, 200_000_000).len() >= 4, "{changes:?}");
}

#[test]
fn a_waiting_core_skips_ahead_to_the_next_alarm() {
    let mut chip = blink();
    run_ms(&mut chip, 10);
    let before = chip.core.retired;
    run_ms(&mut chip, 90);
    // 80 ms at 200 MHz would be 16 million cycles; delay() sleeps in WFE
    // between timer alarms, so almost none of them execute instructions.
    assert!(
        chip.core.retired - before < 10_000,
        "{}",
        chip.core.retired - before
    );
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! Chip-level tests: the memory map, booting an image, the run loop.

use super::image::testimage::{build, row};
use super::image::{PART_SUBTYPE_FACTORY, PART_TYPE_APP};
use super::*;
use crate::rv32::testutil::{addi, jal, jalr, lui, store};

const APP_OFFSET: usize = 0x1_0000;

/// A 4 MiB flash with a one-row partition table and `app` at 0x10000.
fn flash_with(app: &[u8]) -> Vec<u8> {
    let mut flash = vec![ERASED; APP_OFFSET + app.len()];
    let table = row(
        PART_TYPE_APP,
        PART_SUBTYPE_FACTORY,
        APP_OFFSET as u32,
        0x10_0000,
        "factory",
    );
    flash[0x8000..0x8000 + table.len()].copy_from_slice(&table);
    flash[APP_OFFSET..].copy_from_slice(app);
    flash
}

fn words(ws: &[u32]) -> Vec<u8> {
    ws.iter().flat_map(|w| w.to_le_bytes()).collect()
}

const A0: u32 = 10;
const A1: u32 = 11;
const T0: u32 = 5;
const RA: u32 = 1;

#[test]
fn boot_maps_flash_segments_copies_ram_segments_and_starts_on_the_rom_stack() {
    let code = words(&[0xDEAD_BEEF]);
    // Offsets inside the image: header 24, then each segment header is 8.
    // The first segment's data is at 0x20, the second's at 0x2C.
    let img = build(
        0x4200_0020,
        &[
            (0x4200_0020, &code),
            (0x3C01_002C, b"rodata"),
            (0x4038_0000, &[1, 2, 3, 4]),
            (0x3FC8_0010, &[5, 6]),
            (0x5000_0000, &[7]),
        ],
    );
    let mut soc = Esp32c3::new();
    let app = soc.load_flash(&flash_with(&img)).unwrap();
    assert_eq!(app.segments.len(), 5);
    assert_eq!(soc.hart.pc, 0x4200_0020);
    assert_eq!(soc.hart.x(2), ROM_STACK_START);
    // Page 0 of the linear space is flash page 1, where the image starts.
    assert_eq!(soc.bus.mmu.entry(0), 1);
    assert_eq!(soc.bus.mmu.entry(1), 1);
    assert_eq!(soc.bus.read(0x4200_0020, Width::Word), Ok(0xDEAD_BEEF));
    assert_eq!(
        soc.bus.read(0x3C01_002C, Width::Word),
        Ok(u32::from_le_bytes(*b"roda"))
    );
    assert_eq!(soc.bus.read(0x4038_0000, Width::Word), Ok(0x0403_0201));
    assert_eq!(soc.bus.read(0x3FC8_0010, Width::Half), Ok(0x0605));
    assert_eq!(soc.bus.read(0x5000_0000, Width::Byte), Ok(7));
    // Unmapped flash pages fault.
    assert_eq!(soc.bus.read(0x4210_0000, Width::Word), Err(BusFault));
}

#[test]
fn a_padding_segment_at_address_zero_is_skipped() {
    // esptool's alignment padding: a segment loaded at 0, between RAM and code.
    let img = build(
        0x4200_0020,
        &[(0x3FC8_0000, &[9]), (0, &[0; 64]), (0x4200_0020, &[0; 4])],
    );
    let mut soc = Esp32c3::new();
    let app = soc
        .load_flash(&flash_with(&img))
        .expect("padding does not stop the boot");
    assert_eq!(app.segments.len(), 3);
    assert_eq!(soc.bus.read(0x3FC8_0000, Width::Byte), Ok(9));
}

#[test]
fn flash_windows_are_read_only() {
    let img = build(0x4200_0020, &[(0x4200_0020, &[0; 4])]);
    let mut soc = Esp32c3::new();
    soc.load_flash(&flash_with(&img)).unwrap();
    assert_eq!(soc.bus.write(0x4200_0020, Width::Word, 1), Err(BusFault));
    assert_eq!(soc.bus.write(0x3C00_0020, Width::Word, 1), Err(BusFault));
}

#[test]
fn sram_is_one_memory_seen_from_two_buses() {
    let mut soc = Esp32c3::new();
    soc.bus
        .write(0x3FC7_C000, Width::Word, 0x1234_5678)
        .unwrap();
    assert_eq!(soc.bus.read(0x4037_C000, Width::Word), Ok(0x1234_5678));
    soc.bus
        .write(0x403D_FFFC, Width::Word, 0xCAFE_F00D)
        .unwrap();
    assert_eq!(soc.bus.read(0x3FCD_FFFC, Width::Word), Ok(0xCAFE_F00D));
    // A word hanging off the end of SRAM faults instead of wrapping.
    assert_eq!(soc.bus.read(0x3FCD_FFFE, Width::Word), Err(BusFault));
    assert_eq!(soc.bus.read(0x3FC7_BFFC, Width::Word), Err(BusFault));
}

#[test]
fn the_mmu_table_is_addressable_as_registers() {
    let mut soc = Esp32c3::new();
    assert_eq!(soc.bus.read(MMU_TABLE + 8, Width::Word), Ok(MMU_INVALID));
    soc.bus.flash[0x3_0000] = 0xA5;
    soc.bus.write(MMU_TABLE + 8, Width::Word, 3).unwrap();
    assert_eq!(soc.bus.read(0x3C02_0000, Width::Byte), Ok(0xA5));
    assert!(soc.bus.unmodelled().is_empty());
}

#[test]
fn registers_without_a_model_remember_writes_and_are_logged() {
    let mut soc = Esp32c3::new();
    // Inside the peripheral window, where no block lives.
    let reg = 0x600F_F004;
    soc.bus.write(reg, Width::Word, 0x0000_1100).unwrap();
    // A byte write changes one byte of the register.
    soc.bus.write(reg + 1, Width::Byte, 0x22).unwrap();
    assert_eq!(soc.bus.read(reg, Width::Word), Ok(0x0000_2200));
    assert_eq!(soc.bus.read(reg + 1, Width::Byte), Ok(0x22));
    let log = soc.bus.unmodelled()[&reg];
    assert_eq!(log.writes, 2);
    assert_eq!(log.last_write, 0x2200);
    assert!(log.reads >= 2);
}

#[test]
fn the_performance_counter_follows_the_clock_once_enabled() {
    // The CPU starts at the bootloader's 80 MHz: two ticks per cycle.
    let mut soc = Esp32c3::new();
    soc.bus.now = 100;
    assert_eq!(
        soc.bus.csr_read(CSR_PCCR),
        Some(50),
        "counting from the start"
    );
    assert!(soc.bus.csr_write(CSR_PCMR, 0));
    soc.bus.now = 500;
    assert_eq!(soc.bus.csr_read(CSR_PCCR), Some(50), "stopped");
    assert!(soc.bus.csr_write(CSR_PCCR, 0));
    assert!(soc.bus.csr_write(CSR_PCMR, 1));
    soc.bus.now = 1_500;
    assert_eq!(soc.bus.csr_read(CSR_PCCR), Some(500));
    assert!(soc.bus.csr_write(CSR_PCCR, 7));
    soc.bus.now = 1_550;
    assert_eq!(soc.bus.csr_read(CSR_PCCR), Some(32));
    assert!(soc.bus.csr_write(CSR_PCMR, 0));
    soc.bus.now = 9_999;
    assert_eq!(soc.bus.csr_read(CSR_PCCR), Some(32), "stopped");
    assert_eq!(soc.bus.csr_read(0x300), None, "mstatus stays the hart's");
}

#[test]
fn the_cycle_counter_counts_cycles_of_the_cpu_clock_the_registers_select() {
    let mut soc = Esp32c3::new();
    let read = |soc: &mut Esp32c3, reg| soc.bus.read(reg, Width::Word).unwrap();
    // The bootloader hands over on the PLL (SOC_CLK_SEL 1) at 80 MHz
    // (CPUPERIOD_SEL 0), the fields `rtc_clk_cpu_freq_get_config` reads.
    assert_eq!(read(&mut soc, SYSTEM_SYSCLK_CONF) >> 10 & 3, 1);
    assert_eq!(read(&mut soc, SYSTEM_CPU_PER_CONF) & 3, 0);
    // 1 000 ticks of 160 MHz are 500 cycles of 80 MHz.
    soc.bus.now = 1_000;
    assert_eq!(soc.bus.csr_read(CSR_PCCR), Some(500));
    // ESP-IDF's `esp_clk_init` switches to 160 MHz (CPUPERIOD_SEL 1): one
    // cycle per tick, so 600 more ticks are 600 more cycles.
    let per = read(&mut soc, SYSTEM_CPU_PER_CONF);
    soc.bus
        .write(SYSTEM_CPU_PER_CONF, Width::Word, per & !3 | 1)
        .unwrap();
    soc.bus.now = 1_600;
    assert_eq!(soc.bus.csr_read(CSR_PCCR), Some(1_100));
    // `esp_restart_noos` goes back to the 40 MHz crystal, PRE_DIV_CNT 0
    // (divide by 1): four ticks per cycle, so 400 ticks are 100 cycles.
    soc.bus.write(SYSTEM_SYSCLK_CONF, Width::Word, 0).unwrap();
    soc.bus.now = 2_000;
    assert_eq!(soc.bus.csr_read(CSR_PCCR), Some(1_200));
    // RC_FAST (SOC_CLK_SEL 2) at its nominal 17.5 MHz, divided by 1:
    // 3 200 ticks × 17.5 / 160 = 350 cycles.
    soc.bus
        .write(SYSTEM_SYSCLK_CONF, Width::Word, 2 << 10)
        .unwrap();
    soc.bus.now = 5_200;
    assert_eq!(soc.bus.csr_read(CSR_PCCR), Some(1_550));
    assert!(
        soc.bus.unmodelled().is_empty(),
        "the clock registers have a model"
    );
}

#[test]
fn a_reset_hands_over_at_80_mhz_again_and_restarts_the_count() {
    const RTC_CNTL_STORE5: u32 = rtc_cntl::BASE + rtc_cntl::STORE5;
    let img = build(0x4200_0020, &[(0x4200_0020, &words(&[jal(0, 0)]))]);
    let mut soc = Esp32c3::new();
    soc.load_flash(&flash_with(&img)).unwrap();
    let per = soc.bus.read(SYSTEM_CPU_PER_CONF, Width::Word).unwrap();
    soc.bus
        .write(SYSTEM_CPU_PER_CONF, Width::Word, per & !3 | 1)
        .unwrap();
    // `esp_restart_noos` records a 40 MHz APB clock in STORE5 before the
    // CPU reset: 40 000 000 >> 12 = 9 765 = 0x2625, in both halves.
    soc.bus
        .write(RTC_CNTL_STORE5, Width::Word, 0x2625_2625)
        .unwrap();
    soc.run(10);
    let at = soc.bus.now;
    soc.reset(rom::RTC_SW_CPU_RESET);
    // The bootloader, seeing an APB clock below 80 MHz, runs `rtc_clk_init`
    // for 80 MHz, which also records it: 80 000 000 >> 12 = 19 531 = 0x4C4B.
    assert_eq!(
        soc.bus.read(SYSTEM_CPU_PER_CONF, Width::Word).unwrap() & 3,
        0
    );
    assert_eq!(soc.bus.read(RTC_CNTL_STORE5, Width::Word), Ok(0x4C4B_4C4B));
    soc.bus.now = at + 1_000;
    assert_eq!(soc.bus.csr_read(CSR_PCCR), Some(500));
}

#[test]
fn the_random_number_register_never_repeats_soon_and_replays_exactly() {
    let draw = || {
        let mut soc = Esp32c3::new();
        (0..1000)
            .map(|_| soc.bus.read(WDEV_RND, Width::Word).unwrap())
            .collect::<Vec<_>>()
    };
    let a = draw();
    assert_eq!(a, draw());
    let mut sorted = a.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), 1000);
    assert!(soc_unmodelled_is_empty());
}

fn soc_unmodelled_is_empty() -> bool {
    let mut soc = Esp32c3::new();
    let _ = soc.bus.read(WDEV_RND, Width::Word);
    soc.bus.unmodelled().is_empty()
}

#[test]
fn console_bytes_queued_at_a_reset_still_come_out() {
    let img = build(0x4200_0020, &[(0x4200_0020, &words(&[jal(0, 0)]))]);
    let mut soc = Esp32c3::new();
    soc.load_flash(&flash_with(&img)).unwrap();
    soc.bus.uart[0].transmit_blocking(b"last words", 0);
    soc.run(10);
    soc.reset(rom::RTC_SW_CPU_RESET);
    assert_eq!(soc.take_console(), b"last words");
    assert_eq!(soc.resets(), [(10, rom::RTC_SW_CPU_RESET)]);
    soc.boot().unwrap();
    assert!(soc.resets().is_empty(), "power-on starts the log again");
}

#[test]
fn the_console_follows_a_serial_port_opened_on_usb() {
    let img = build(0x4200_0020, &[(0x4200_0020, &words(&[jal(0, 0)]))]);
    let mut soc = Esp32c3::new();
    soc.load_flash(&flash_with(&img)).unwrap();
    let usb = |soc: &mut Esp32c3, off: u32, v: u32| {
        soc.bus.write(usj::BASE + off, Width::Word, v).unwrap();
    };
    let put_usb = |soc: &mut Esp32c3, text: &[u8]| {
        for b in text {
            usb(soc, usj::EP1, u32::from(*b));
        }
        usb(soc, usj::EP1_CONF, usj::WR_DONE);
    };
    // ESP-IDF's console writes to both ports: the console is UART0. Two
    // milliseconds are enough for the host to take the packet and for three
    // bytes at 115 200 baud.
    let now = soc.bus.now;
    soc.bus.uart[0].transmit_blocking(b"log", now);
    put_usb(&mut soc, b"log");
    soc.run(2 * usj::FRAME_TICKS);
    assert_eq!(soc.take_console(), b"log");
    assert!(!soc.console_on_usb());

    // HWCDC::begin enables the receive interrupt: from here on the console
    // is the USB port, and UART0 is not heard.
    usb(
        &mut soc,
        usj::INT_ENA,
        usj::INT_SERIAL_IN_EMPTY | usj::INT_SERIAL_OUT_RECV_PKT,
    );
    assert!(soc.console_on_usb());
    let now = soc.bus.now;
    soc.bus.uart[0].transmit_blocking(b"uart", now);
    put_usb(&mut soc, b"usb");
    soc.run(2 * usj::FRAME_TICKS);
    assert_eq!(soc.take_console(), b"usb");
    // Typed input goes to the USB port, a transaction later (which is where
    // this run would stop, so one tick more).
    soc.console_input(b"k");
    soc.run(usj::transaction_ticks(1) + 1);
    assert_eq!(
        soc.bus.read(usj::BASE + usj::EP1, Width::Word),
        Ok(u32::from(b'k'))
    );

    // A reset of the chip keeps the port as the console; a power-on does
    // not.
    soc.reset(rom::RTC_SW_CPU_RESET);
    assert!(soc.console_on_usb());
    soc.boot().unwrap();
    assert!(!soc.console_on_usb());
}

#[test]
fn erased_flash_does_not_boot() {
    let mut soc = Esp32c3::new();
    assert_eq!(soc.load_flash(&[]), Err(ImageError::NoPartitionTable));
}

#[test]
fn a_program_in_flash_calls_the_rom_and_writes_sram() {
    // The code is 28 bytes at image offset 0x20, so the string segment's
    // data starts at 0x20 + 28 + 8 = 0x44; linking it at 0x3C01_0044 keeps
    // the page offset, as esptool's layout does.
    //
    // 0x4200_0020  lui   a0, 0x3C010
    //              addi  a0, a0, 0x44          the string
    //              lui   t0, 0x40000
    //              jalr  ra, 0x40(t0)          esp_rom_printf
    //              lui   a1, 0x3FC80
    //              sw    a0, 0(a1)             printf's return value
    // 0x4200_0038  jal   x0, 0                 park
    let code = words(&[
        lui(A0, 0x3C010),
        addi(A0, A0, 0x44),
        lui(T0, 0x40000),
        jalr(RA, T0, 0x40),
        lui(A1, 0x3FC80),
        store(2, A0, A1, 0),
        jal(0, 0),
    ]);
    let img = build(
        0x4200_0020,
        &[(0x4200_0020, &code), (0x3C01_0044, b"up %d\n\0")],
    );
    let mut soc = Esp32c3::new();
    soc.load_flash(&flash_with(&img)).unwrap();
    soc.hart.set_x(A1 as usize, 7);
    // Five bytes at 115200 baud: 5 * 13885 ticks on the wire.
    soc.run(100_000);
    assert_eq!(soc.halt(), None);
    assert_eq!(soc.take_console(), b"up 7\n");
    assert_eq!(soc.bus.read(0x3FC8_0000, Width::Word), Ok(5));
    assert_eq!(soc.hart.pc, 0x4200_0038, "parked on the final jump");
    assert!(soc.bus.now >= 100_000);
}

#[test]
fn an_unmodelled_rom_call_halts_and_time_still_passes() {
    let code = words(&[lui(T0, 0x40000), jalr(RA, T0, 0x10)]);
    let img = build(0x4200_0020, &[(0x4200_0020, &code)]);
    let mut soc = Esp32c3::new();
    soc.load_flash(&flash_with(&img)).unwrap();
    soc.run(100);
    assert_eq!(soc.halt(), Some(&Halt::UnimplementedRom(0x4000_0010)));
    assert_eq!(soc.bus.now, 100);
}

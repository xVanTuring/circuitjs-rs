// SPDX-License-Identifier: GPL-2.0-or-later
//! A Raspberry Pi RP2040: a Cortex-M0+ core ([`crate::armv6m`]), the
//! bootrom's functions, SRAM, flash behind XIP, and the peripherals.
//!
//! This is **not** a port of CircuitJS1, which has no microcontroller. The
//! normative sources are the RP2040 datasheet and the pico-sdk 2.x register
//! headers (`src/rp2040/hardware_regs/include/hardware/regs/*.h`) shipped
//! with arduino-pico 6.1.0.
//!
//! # Boot
//!
//! [`Rp2040::power_on`] does what the bootrom does on core 0: honour a
//! watchdog boot request left in the scratch registers, otherwise check
//! boot2 (the first 256 bytes of flash) against its CRC, copy it to the end
//! of SRAM and enter it with `lr = 0`. boot2 then really runs: it sets up
//! the SSI (`ssi.rs`), programs the flash's quad-enable bit, and vectors
//! into the application at 0x1000_0100. Core 1 stays in the bootrom's wait
//! loop, which is not modelled; firmware that starts it is not supported.
//!
//! # The ROM
//!
//! No Raspberry Pi code is loaded. The ROM window holds the tables the SDK
//! reads, and every function pointer in them is a trap address: when the
//! core is about to execute one, `rom.rs` (and `rom_float.rs`, the float
//! and double libraries) do the work natively and return to `lr`.
//!
//! # Time
//!
//! Time is counted in `clk_sys` cycles ([`SocBus::now`]); [`clock::Clock`]
//! turns them into the nanoseconds and microseconds the TIMER and the host
//! see, following every change of `clk_sys` the firmware makes. Peripherals
//! report the next cycle they have something to do; the run loop services
//! them there, and a core waiting in `WFI`/`WFE` skips straight to it.
//!
//! # Reproducibility
//!
//! Integer arithmetic and fixed tables only, apart from the float library,
//! which uses only IEEE 754 basic operations (correctly rounded everywhere):
//! the same flash contents and the same inputs replay the same instruction
//! sequence on every platform.

pub mod adc;
pub mod clock;
pub mod fpmath;
pub mod gpio;
pub mod i2c;
pub mod pio;
pub mod pwm;
mod rom;
mod rom_float;
pub mod sio;
pub mod spi;
pub mod ssi;
pub mod system;
pub mod timer;
pub mod uart;
pub mod uf2;
pub mod usb;

pub use gpio::{PadChange, PadDrive};
pub use rom::{crc32_mpeg2, RomFn};

use crate::armv6m::{Bus, BusFault, Core, Stop, Wait, Width};
use adc::Adc;
use clock::Clock;
use gpio::Gpio;
use i2c::I2c;
use pio::Pio;
use pwm::Pwm;
use sio::Sio;
use spi::Spi;
use ssi::Ssi;
use std::collections::BTreeMap;
use system::System;
use timer::Timer;
use uart::Uart;
use usb::Usb;

pub const ROM_END: u32 = rom::ROM_SIZE as u32;
pub const XIP_BASE: u32 = 0x1000_0000;
pub const XIP_SRAM_BASE: u32 = 0x1500_0000;
pub const XIP_SRAM_SIZE: usize = 0x4000;
pub const SRAM_BASE: u32 = 0x2000_0000;
/// SRAM0..5: 256 KiB striped plus two 4 KiB banks.
pub const SRAM_SIZE: usize = 0x4_2000;
pub const USB_DPRAM_BASE: u32 = 0x5010_0000;
pub const USB_DPRAM_SIZE: usize = 0x1000;
pub const FLASH_SIZE: usize = uf2::FLASH_SIZE;

/// Interrupt numbers (datasheet §2.3.2, `intctrl.h`).
pub const IRQ_TIMER_0: u32 = 0;
pub const IRQ_PWM_WRAP: u32 = 4;
pub const IRQ_USBCTRL: u32 = 5;
pub const IRQ_PIO0_0: u32 = 7;
pub const IRQ_IO_BANK0: u32 = 13;
pub const IRQ_SIO_PROC0: u32 = 15;
pub const IRQ_SPI0: u32 = 18;
pub const IRQ_UART0: u32 = 20;
pub const IRQ_ADC_FIFO: u32 = 22;
pub const IRQ_I2C0: u32 = 23;

/// The UART TX pins (function 2): UART0 on GP0/12/16/28, UART1 on
/// GP4/8/20/24 (datasheet §2.19.2).
const UART_TX_PINS: [[usize; 4]; 2] = [[0, 12, 16, 28], [4, 8, 20, 24]];
/// And the RX pins, each one above its TX pin.
const UART_RX_PINS: [[usize; 4]; 2] = [[1, 13, 17, 29], [5, 9, 21, 25]];
/// How many bytes a UART's line output keeps for a host not collecting it.
const LINE_OUT_CAPACITY: usize = 16 * 1024;

/// Why the chip stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Halt {
    /// The program called a ROM function the model does not have.
    UnimplementedRom(u32),
    /// A ROM function was handed a pointer nothing answers at.
    RomAccessFault { function: u32, addr: u32 },
    /// boot2's CRC does not match: the bootrom would start USB mass storage.
    NoBootableImage,
    /// `reset_usb_boot`: the chip went to its BOOTSEL USB bootloader.
    UsbBoot,
    /// The core locked up (a fault inside HardFault) at this address.
    Lockup(u32),
}

impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Halt::UnimplementedRom(a) => write!(f, "call to unmodelled ROM function {a:#06x}"),
            Halt::RomAccessFault { function, addr } => {
                write!(f, "ROM function {function:#06x} faulted at {addr:#010x}")
            }
            Halt::NoBootableImage => write!(f, "no valid boot2 in flash (BOOTSEL mode)"),
            Halt::UsbBoot => write!(f, "rebooted into the USB bootloader (BOOTSEL)"),
            Halt::Lockup(pc) => write!(f, "core locked up at {pc:#010x}"),
        }
    }
}

/// Reads and writes that reached a register no model owns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unmodelled {
    pub reads: u32,
    pub writes: u32,
    pub last_write: u32,
}

/// Why the chip is resetting itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResetKind {
    /// The watchdog counted out (true) or was triggered by software.
    Watchdog(bool),
    /// SYSRESETREQ from AIRCR.
    System,
}

/// Everything the core reaches through its bus.
pub struct SocBus {
    rom: Vec<u8>,
    sram: Vec<u8>,
    pub flash: Vec<u8>,
    xip_sram: Vec<u8>,
    usb_dpram: Vec<u8>,
    pub system: System,
    pub gpio: Gpio,
    pub sio: Sio,
    pub timer: Timer,
    pub ssi: Ssi,
    pub uart: [Uart; 2],
    pub adc: Adc,
    pub pwm: Pwm,
    pub i2c: [I2c; 2],
    pub spi: [Spi; 2],
    pub pio: [Pio; 2],
    pub usb: Usb,
    pub clock: Clock,
    /// What the UARTs and the USB serial port have sent, until the host
    /// collects it.
    console: Vec<u8>,
    /// Bytes each UART has finished sending, for the board to put on the
    /// line its TX pin is wired to ([`crate::uart`]).
    line_out: [Vec<u8>; 2],
    /// `clk_sys` cycles since power-on.
    pub now: u64,
    /// The earliest cycle a peripheral has something to do.
    next_event: u64,
    /// The interrupt lines as last computed, bit n for IRQn.
    lines: u32,
    reset_request: Option<ResetKind>,
    fallback: BTreeMap<u32, u32>,
    unmodelled: BTreeMap<u32, Unmodelled>,
}

fn le_get(mem: &[u8], off: usize, width: Width) -> u32 {
    match width {
        Width::Byte => mem[off].into(),
        Width::Half => u16::from_le_bytes([mem[off], mem[off + 1]]).into(),
        Width::Word => u32::from_le_bytes([mem[off], mem[off + 1], mem[off + 2], mem[off + 3]]),
    }
}

fn le_put(mem: &mut [u8], off: usize, width: Width, value: u32) {
    let n = width as usize;
    mem[off..off + n].copy_from_slice(&value.to_le_bytes()[..n]);
}

impl SocBus {
    fn new(flash: Vec<u8>) -> Self {
        let system = System::after_bootrom();
        let clock = Clock::new(system.clk_sys_hz());
        let mut bus = SocBus {
            rom: rom::image(),
            sram: vec![0; SRAM_SIZE],
            flash,
            xip_sram: vec![0; XIP_SRAM_SIZE],
            usb_dpram: vec![0; USB_DPRAM_SIZE],
            system,
            gpio: Gpio::default(),
            sio: Sio::default(),
            timer: Timer::new(),
            ssi: Ssi::default(),
            uart: [Uart::default(), Uart::default()],
            adc: Adc::new(),
            pwm: Pwm::default(),
            i2c: [I2c::default(), I2c::default()],
            spi: [Spi::default(), Spi::default()],
            pio: [Pio::default(), Pio::default()],
            usb: Usb::default(),
            clock,
            console: Vec::new(),
            line_out: [Vec::new(), Vec::new()],
            now: 0,
            next_event: 0,
            lines: 0,
            reset_request: None,
            fallback: BTreeMap::new(),
            unmodelled: BTreeMap::new(),
        };
        bus.retime();
        bus
    }

    pub fn unmodelled(&self) -> &BTreeMap<u32, Unmodelled> {
        &self.unmodelled
    }

    /// Microseconds since power-on.
    pub fn micros(&self) -> u64 {
        self.clock.us_at(self.now)
    }

    /// Nanoseconds since power-on.
    pub fn nanos(&self) -> u64 {
        self.clock.ns_at(self.now)
    }

    /// Bring the timed blocks up to now, recompute the interrupt lines, and
    /// work out when to look again.
    pub fn service(&mut self) {
        let now = self.now;
        self.pio_catch_up();
        let us = self.micros();
        self.timer.update(us);
        if self.system.watchdog_deadline_us().is_some_and(|d| d <= us) {
            self.reset_request = Some(ResetKind::Watchdog(true));
        }
        for u in &mut self.uart {
            u.update(now);
        }
        for (u, line) in self.uart.iter_mut().zip(&mut self.line_out) {
            let sent = u.take_sent();
            if line.len() + sent.len() > LINE_OUT_CAPACITY {
                line.clear();
            }
            line.extend_from_slice(&sent);
            self.console.extend(sent);
        }
        self.adc.update(now);
        self.pwm.update(now);
        for i in &mut self.i2c {
            i.update(now);
        }
        for n in 0..2 {
            self.spi[n].rx_source = self.spi_rx_source(n);
            self.spi[n].update(now);
            self.route_spi_edges(n);
        }
        for (tick, pin, level) in self.pwm.take_edges() {
            let ns = self.clock.ns_at(tick);
            self.gpio
                .set_function_output(gpio::FUNC_PWM, pin, level, true, ns);
        }
        self.usb.update(self.clock.ns_at(now), &mut self.usb_dpram);
        self.console.extend(self.usb.take_received());
        self.sync_interrupts();
        let usb = self.usb.next_event().map(|ns| self.clock.cycle_at_ns(ns));
        let timer = self.timer.next_event_us();
        let wd = self.system.watchdog_deadline_us();
        let next_us = timer.into_iter().chain(wd).min();
        let from_us = next_us.map(|us| self.clock.cycle_at_us(us));
        let cycles = self
            .uart
            .iter()
            .filter_map(|u| u.next_event())
            .chain(self.adc.next_event())
            .chain(self.pwm.next_event())
            .chain(self.i2c.iter().filter_map(|i| i.next_event()))
            .chain(self.spi.iter().filter_map(|s| s.next_event()))
            .chain(self.pio.iter().filter_map(|p| p.next_event()))
            .chain(usb);
        self.next_event = from_us
            .into_iter()
            .chain(cycles)
            .min()
            .map_or(u64::MAX, |c| c.max(now + 1));
    }

    fn sync_interrupts(&mut self) {
        let mut lines = 0u32;
        for n in 0..4 {
            lines |= (self.timer.irq(n) as u32) << (IRQ_TIMER_0 + n as u32);
        }
        lines |= (self.pwm.irq() as u32) << IRQ_PWM_WRAP;
        lines |= (self.usb.irq() as u32) << IRQ_USBCTRL;
        lines |= (self.gpio.irq(0) as u32) << IRQ_IO_BANK0;
        lines |= (self.sio.irq(0) as u32) << IRQ_SIO_PROC0;
        lines |= (self.uart[0].irq() as u32) << IRQ_UART0;
        lines |= (self.uart[1].irq() as u32) << (IRQ_UART0 + 1);
        lines |= (self.adc.irq() as u32) << IRQ_ADC_FIFO;
        lines |= (self.i2c[0].irq() as u32) << IRQ_I2C0;
        lines |= (self.i2c[1].irq() as u32) << (IRQ_I2C0 + 1);
        lines |= (self.spi[0].irq() as u32) << IRQ_SPI0;
        lines |= (self.spi[1].irq() as u32) << (IRQ_SPI0 + 1);
        for (n, p) in self.pio.iter().enumerate() {
            let [a, b] = p.irq_lines();
            lines |= (a as u32) << (IRQ_PIO0_0 + 2 * n as u32);
            lines |= (b as u32) << (IRQ_PIO0_0 + 2 * n as u32 + 1);
        }
        self.lines = lines;
    }

    /// Bring the PIO blocks up to now, hand their pin changes to the pads,
    /// and show them the pads' present levels from here on.
    fn pio_catch_up(&mut self) {
        if !self.pio[0].active() && !self.pio[1].active() {
            return;
        }
        let now = self.now;
        for n in 0..2 {
            self.pio[n].run_to(now);
            let func = gpio::FUNC_PIO0 + n;
            for (tick, out, dir) in self.pio[n].take_changes() {
                let ns = self.clock.ns_at(tick);
                for pin in 0..gpio::PINS {
                    let (o, d) = (out >> pin & 1 != 0, dir >> pin & 1 != 0);
                    self.gpio.set_function_output(func, pin, o, d, ns);
                }
            }
        }
        let inputs = self.gpio.gpio_in();
        for p in &mut self.pio {
            p.set_inputs(inputs, now);
        }
    }

    /// The first pin with the SPI function in `role` for controller `n`
    /// (GPIOs 0-7 and 16-23 are SPI0's, 8-15 and 24-29 SPI1's).
    fn spi_pin(&self, n: usize, role: usize) -> Option<usize> {
        let pins = self.gpio.pins_with_function(gpio::FUNC_SPI);
        (0..gpio::PINS).find(|&p| pins >> p & 1 != 0 && (p >> 3) & 1 == n && p & 3 == role)
    }

    /// What SPI controller `n`'s receive line will read: its MISO pin wired
    /// to its MOSI pin reads back what goes out; otherwise the pin's level.
    fn spi_rx_source(&self, n: usize) -> spi::RxSource {
        let Some(rx) = self.spi_pin(n, spi::ROLE_RX) else {
            return spi::RxSource::Level(false);
        };
        let looped = self
            .spi_pin(n, spi::ROLE_TX)
            .is_some_and(|tx| self.gpio.wired_together(rx, tx));
        if looped {
            spi::RxSource::Loop
        } else {
            spi::RxSource::Level(self.gpio.gpio_in() >> rx & 1 != 0)
        }
    }

    /// Hand SPI controller `n`'s output edges to the pins that carry them.
    fn route_spi_edges(&mut self, n: usize) {
        for (tick, role, level) in self.spi[n].take_edges() {
            let ns = self.clock.ns_at(tick);
            for p in (0..gpio::PINS).filter(|&p| (p >> 3) & 1 == n && p & 3 == role) {
                self.gpio
                    .set_function_output(gpio::FUNC_SPI, p, level, true, ns);
            }
        }
    }

    /// `clk_sys` may have changed: follow it from now on, and tell the
    /// peripherals that time themselves from clocks.
    fn retime(&mut self) {
        let hz = self.system.clk_sys_hz();
        if hz != 0 {
            self.clock.set_hz(self.now, hz);
        }
        let sys = self.clock.hz();
        let peri = self.system.clk_peri_hz();
        for u in &mut self.uart {
            u.set_clocks(peri, sys);
        }
        for s in &mut self.spi {
            s.set_clocks(peri, sys);
        }
        self.adc.set_clocks(sys, self.system.clk_adc_hz());
    }

    /// Put blocks into reset.
    fn apply_resets(&mut self, asserted: u32) {
        let now = self.nanos();
        if asserted & system::RESET_TIMER != 0 {
            self.timer = Timer::new();
        }
        if asserted & system::RESET_IO_BANK0 != 0 {
            self.gpio.reset_io(now);
        }
        if asserted & system::RESET_PADS_BANK0 != 0 {
            self.gpio.reset_pads(now);
        }
        for (n, bit) in [system::RESET_UART0, system::RESET_UART1]
            .into_iter()
            .enumerate()
        {
            if asserted & bit != 0 {
                let sent = self.uart[n].drain();
                self.console.extend(sent);
                self.uart[n] = Uart::default();
                self.update_uart_pins(n);
            }
        }
        for (n, bit) in [system::RESET_SPI0, system::RESET_SPI1]
            .into_iter()
            .enumerate()
        {
            if asserted & bit != 0 {
                self.spi[n] = Spi::default();
            }
        }
        for (n, bit) in [system::RESET_I2C0, system::RESET_I2C1]
            .into_iter()
            .enumerate()
        {
            if asserted & bit != 0 {
                let old = std::mem::take(&mut self.i2c[n]);
                self.i2c[n].carry_over(old);
            }
        }
        for (n, bit) in [system::RESET_PIO0, system::RESET_PIO1]
            .into_iter()
            .enumerate()
        {
            if asserted & bit != 0 {
                self.pio[n] = Pio::default();
                for pin in 0..gpio::PINS {
                    self.gpio
                        .set_function_output(gpio::FUNC_PIO0 + n, pin, false, false, now);
                }
            }
        }
        if asserted & system::RESET_USBCTRL != 0 {
            // The host sees the device go away; what it received stays.
            self.console.extend(self.usb.take_received());
            self.usb = Usb::default();
        }
        if asserted & system::RESET_ADC != 0 {
            let inputs = self.adc.clone();
            self.adc = Adc::new();
            self.adc.take_inputs_from(&inputs);
        }
        if asserted & system::RESET_PWM != 0 {
            self.pwm = Pwm::default();
            for pin in 0..30 {
                self.gpio
                    .set_function_output(gpio::FUNC_PWM, pin, false, true, now);
            }
        }
        self.retime();
    }

    /// A UART's TX pins idle high while it transmits.
    fn update_uart_pins(&mut self, n: usize) {
        let on = self.uart[n].tx_active();
        let ns = self.nanos();
        for &pin in &UART_TX_PINS[n] {
            self.gpio
                .set_function_output(gpio::FUNC_UART, pin, true, on, ns);
        }
    }

    /// The UART the console talks to: UART0 unless only UART1 is enabled.
    fn console_uart(&self) -> usize {
        if !self.uart[0].tx_active() && self.uart[1].tx_active() {
            1
        } else {
            0
        }
    }

    /// A peripheral register read at `reg` (word aligned, alias removed).
    fn register_read(&mut self, reg: u32) -> u32 {
        let now_ns = self.nanos();
        let base = reg & !0x3FFF;
        let off = reg & 0x3FFF;
        let modelled = match base {
            gpio::IO_BANK0_BASE => self.gpio.read_io(off, self.sio.gpio_out, self.sio.gpio_oe),
            gpio::PADS_BANK0_BASE => self.gpio.read_pads(off),
            timer::BASE => self.timer.read(off, now_ns / 1000),
            ssi::BASE => self.ssi.read(off),
            uart::UART0_BASE | uart::UART1_BASE => {
                let n = (base == uart::UART1_BASE) as usize;
                let v = self.uart[n].read(off, self.now);
                // Reading the receive FIFO can drop the interrupt.
                self.sync_interrupts();
                v
            }
            adc::BASE => self.adc.read(off),
            pwm::BASE => self.pwm.read(off, self.now),
            i2c::I2C0_BASE | i2c::I2C1_BASE => {
                let n = (base == i2c::I2C1_BASE) as usize;
                let v = self.i2c[n].read(off);
                self.sync_interrupts();
                v
            }
            spi::SPI0_BASE | spi::SPI1_BASE => {
                let n = (base == spi::SPI1_BASE) as usize;
                let v = self.spi[n].read(off);
                self.sync_interrupts();
                v
            }
            pio::PIO0_BASE | pio::PIO1_BASE => {
                let n = (base == pio::PIO1_BASE) as usize;
                self.pio_catch_up();
                let v = self.pio[n].read(off, self.now);
                self.sync_interrupts();
                v
            }
            usb::REGS_BASE => {
                self.usb.update(now_ns, &mut self.usb_dpram);
                let v = self.usb.read(off);
                self.sync_interrupts();
                v
            }
            _ => self.system.read(base, off, now_ns),
        };
        if let Some(v) = modelled {
            return v;
        }
        self.unmodelled.entry(reg).or_default().reads += 1;
        self.fallback.get(&reg).copied().unwrap_or(0)
    }

    /// A peripheral register write at `reg` (word aligned, alias applied).
    fn register_write(&mut self, reg: u32, v: u32) {
        let now_ns = self.nanos();
        let now = self.now;
        let base = reg & !0x3FFF;
        let off = reg & 0x3FFF;
        let modelled = match base {
            gpio::IO_BANK0_BASE => self.gpio.write_io(off, v, now_ns),
            gpio::PADS_BANK0_BASE => self.gpio.write_pads(off, v, now_ns),
            timer::BASE => self.timer.write(off, v, now_ns / 1000),
            ssi::BASE => self.ssi.write(off, v, &self.flash),
            uart::UART0_BASE | uart::UART1_BASE => {
                let n = (base == uart::UART1_BASE) as usize;
                let done = self.uart[n].write(off, v, now);
                if off == 0x030 {
                    self.update_uart_pins(n);
                }
                done
            }
            adc::BASE => self.adc.write(off, v, now),
            pwm::BASE => self.pwm.write(off, v, now),
            i2c::I2C0_BASE | i2c::I2C1_BASE => {
                let n = (base == i2c::I2C1_BASE) as usize;
                self.i2c[n].write(off, v, now)
            }
            spi::SPI0_BASE | spi::SPI1_BASE => {
                let n = (base == spi::SPI1_BASE) as usize;
                self.spi[n].rx_source = self.spi_rx_source(n);
                let done = self.spi[n].write(off, v, now);
                self.route_spi_edges(n);
                done
            }
            pio::PIO0_BASE | pio::PIO1_BASE => {
                let n = (base == pio::PIO1_BASE) as usize;
                self.pio_catch_up();
                self.pio[n].write(off, v, now)
            }
            usb::REGS_BASE => {
                self.usb.update(now_ns, &mut self.usb_dpram);
                self.usb.write(off, v)
            }
            _ => match self.system.write(base, off, v, now_ns) {
                Some(fx) => {
                    if fx.clocks {
                        self.retime();
                    }
                    if fx.reset_asserted != 0 {
                        self.apply_resets(fx.reset_asserted);
                    }
                    if fx.watchdog_trigger {
                        self.reset_request = Some(ResetKind::Watchdog(false));
                    }
                    if base == system::IO_QSPI_BASE && off == 0x0C {
                        // GPIO_QSPI_SS_CTRL.OUTOVER: 2 drives chip select
                        // low, 3 high, otherwise the SSI controls it.
                        self.ssi.force_cs(match v >> 8 & 3 {
                            2 => Some(true),
                            3 => Some(false),
                            _ => None,
                        });
                    }
                    true
                }
                None => false,
            },
        };
        if modelled {
            self.service();
            return;
        }
        let log = self.unmodelled.entry(reg).or_default();
        log.writes += 1;
        log.last_write = v;
        self.fallback.insert(reg, v);
    }

    fn peripheral_read(&mut self, addr: u32, width: Width) -> u32 {
        let reg = addr & !3 & !0x3000;
        let v = self.register_read(reg);
        let shift = (addr & 3) * 8;
        match width {
            Width::Word => v,
            Width::Half => v >> shift & 0xFFFF,
            Width::Byte => v >> shift & 0xFF,
        }
    }

    /// APB and AHB peripherals: narrow writes are replicated across the
    /// word (datasheet §2.1.4), and the +0x1000/+0x2000/+0x3000 aliases XOR,
    /// set and clear bits (§2.1.2).
    fn peripheral_write(&mut self, addr: u32, width: Width, value: u32) {
        let v = match width {
            Width::Word => value,
            Width::Half => (value & 0xFFFF) * 0x0001_0001,
            Width::Byte => (value & 0xFF) * 0x0101_0101,
        };
        let reg = addr & !3 & !0x3000;
        let v = match addr >> 12 & 3 {
            0 => v,
            // Write-one-to-clear registers take the mask itself through an
            // alias: TinyUSB clears SIE_STATUS bits with the CLR alias.
            _ if usb::write_clears(reg) => v,
            alias => {
                let old = self.register_read(reg);
                match alias {
                    1 => old ^ v,
                    2 => old | v,
                    _ => old & !v,
                }
            }
        };
        self.register_write(reg, v);
    }

    fn sio_read(&mut self, addr: u32) -> Result<u32, BusFault> {
        if addr & 0xFFF == 0x004 {
            // GPIO_IN: pins a state machine drives read as it left them.
            self.pio_catch_up();
        }
        let gpio_in = self.gpio.gpio_in();
        self.sio.read(0, addr & 0xFFF, gpio_in).ok_or(BusFault)
    }

    fn sio_write(&mut self, addr: u32, v: u32) -> Result<(), BusFault> {
        if (0x010..0x030).contains(&(addr & 0xFFF)) {
            // The state machines saw the pins as they were until now.
            self.pio_catch_up();
        }
        let gpio_changed = self.sio.write(0, addr & 0xFFF, v).ok_or(BusFault)?;
        if gpio_changed {
            let ns = self.nanos();
            self.gpio.set_sio(self.sio.gpio_out, self.sio.gpio_oe, ns);
        }
        self.sync_interrupts();
        Ok(())
    }
}

impl Bus for SocBus {
    fn read(&mut self, addr: u32, width: Width) -> Result<u32, BusFault> {
        match addr >> 24 {
            0x00 if addr < ROM_END => Ok(le_get(&self.rom, addr as usize, width)),
            0x10..=0x13 => {
                let off = (addr & 0x00FF_FFFF) as usize % FLASH_SIZE;
                Ok(le_get(&self.flash, off, width))
            }
            0x14 => Ok(self.peripheral_read(addr, width)),
            0x15 if ((addr & 0x00FF_FFFF) as usize) < XIP_SRAM_SIZE => {
                Ok(le_get(&self.xip_sram, (addr & 0x3FFF) as usize, width))
            }
            0x18 => Ok(self.peripheral_read(addr, width)),
            0x20 => {
                let off = (addr - SRAM_BASE) as usize;
                if off < SRAM_SIZE {
                    Ok(le_get(&self.sram, off, width))
                } else {
                    Err(BusFault)
                }
            }
            0x40 => Ok(self.peripheral_read(addr, width)),
            0x50 if (USB_DPRAM_BASE..USB_DPRAM_BASE + USB_DPRAM_SIZE as u32).contains(&addr) => Ok(
                le_get(&self.usb_dpram, (addr - USB_DPRAM_BASE) as usize, width),
            ),
            0x50 => Ok(self.peripheral_read(addr, width)),
            0xD0 => {
                let v = self.sio_read(addr & !3)?;
                let shift = (addr & 3) * 8;
                Ok(match width {
                    Width::Word => v,
                    Width::Half => v >> shift & 0xFFFF,
                    Width::Byte => v >> shift & 0xFF,
                })
            }
            _ => Err(BusFault),
        }
    }

    fn write(&mut self, addr: u32, width: Width, value: u32) -> Result<(), BusFault> {
        match addr >> 24 {
            // The ROM ignores writes. TinyUSB relies on it: it stores EP0's
            // (absent) endpoint control through a null pointer.
            0x00 if addr < ROM_END => Ok(()),
            0x20 => {
                let off = (addr - SRAM_BASE) as usize;
                if off < SRAM_SIZE {
                    le_put(&mut self.sram, off, width, value);
                    Ok(())
                } else {
                    Err(BusFault)
                }
            }
            // Writes through the XIP window land in the cache, which this
            // model does not keep: they are dropped.
            0x10..=0x13 => Ok(()),
            0x14 | 0x18 | 0x40 => {
                self.peripheral_write(addr, width, value);
                Ok(())
            }
            0x15 if ((addr & 0x00FF_FFFF) as usize) < XIP_SRAM_SIZE => {
                le_put(&mut self.xip_sram, (addr & 0x3FFF) as usize, width, value);
                Ok(())
            }
            0x50 if (USB_DPRAM_BASE..USB_DPRAM_BASE + USB_DPRAM_SIZE as u32).contains(&addr) => {
                let off = (addr - USB_DPRAM_BASE) as usize;
                if (0x80..0x100).contains(&off) {
                    // A buffer control register: the host may have been
                    // waiting for this buffer until now.
                    let ns = self.nanos();
                    self.usb.update(ns, &mut self.usb_dpram);
                    le_put(&mut self.usb_dpram, off, width, value);
                    self.service();
                } else {
                    le_put(&mut self.usb_dpram, off, width, value);
                }
                Ok(())
            }
            0x50 => {
                self.peripheral_write(addr, width, value);
                Ok(())
            }
            0xD0 => {
                let v = match width {
                    Width::Word => value,
                    Width::Half => (value & 0xFFFF) * 0x0001_0001,
                    Width::Byte => (value & 0xFF) * 0x0101_0101,
                };
                self.sio_write(addr & !3, v)
            }
            _ => Err(BusFault),
        }
    }

    fn fetch16(&mut self, addr: u32) -> Result<u16, BusFault> {
        match addr >> 24 {
            0x10..=0x13 => {
                let off = (addr & 0x00FF_FFFF) as usize % FLASH_SIZE;
                Ok(u16::from_le_bytes([self.flash[off], self.flash[off + 1]]))
            }
            0x20 => {
                let off = (addr - SRAM_BASE) as usize;
                if off + 1 < SRAM_SIZE {
                    Ok(u16::from_le_bytes([self.sram[off], self.sram[off + 1]]))
                } else {
                    Err(BusFault)
                }
            }
            _ => self.read(addr, Width::Half).map(|v| v as u16),
        }
    }

    fn now(&self) -> u64 {
        self.now
    }
}

/// One RP2040 (core 0 only).
pub struct Rp2040 {
    pub core: Core,
    pub bus: SocBus,
    halt: Option<Halt>,
    /// The cycle SysTick next wants attention, as last worked out.
    systick_due: u64,
    /// Chip resets since power-on (cycle, and whether the watchdog did it).
    resets: Vec<(u64, bool)>,
}

impl Default for Rp2040 {
    fn default() -> Self {
        Self::new()
    }
}

impl Rp2040 {
    /// A chip with erased flash, not started.
    pub fn new() -> Self {
        Rp2040 {
            core: Core::new(),
            bus: SocBus::new(vec![uf2::ERASED; FLASH_SIZE]),
            halt: Some(Halt::NoBootableImage),
            systick_due: u64::MAX,
            resets: Vec::new(),
        }
    }

    pub fn halt(&self) -> Option<&Halt> {
        self.halt.as_ref()
    }

    pub fn resets(&self) -> &[(u64, bool)] {
        &self.resets
    }

    /// Replace the flash with `image` (erased beyond its end) and power on.
    pub fn load_flash(&mut self, image: &[u8]) -> Result<(), Halt> {
        let mut flash = vec![uf2::ERASED; FLASH_SIZE];
        let n = image.len().min(FLASH_SIZE);
        flash[..n].copy_from_slice(&image[..n]);
        self.bus.flash = flash;
        self.power_on()
    }

    /// Power-on reset: every block fresh, flash and the time kept, then the
    /// bootrom's start.
    pub fn power_on(&mut self) -> Result<(), Halt> {
        self.resets.clear();
        self.restart(None)
    }

    fn restart(&mut self, why: Option<ResetKind>) -> Result<(), Halt> {
        let flash = std::mem::take(&mut self.bus.flash);
        let mut bus = SocBus::new(flash);
        bus.now = self.bus.now;
        // Carry the time line over: the new clock starts where the old one
        // stands, at the ring oscillator's rate.
        bus.clock = self.bus.clock.clone();
        bus.clock.set_hz(bus.now, bus.system.clk_sys_hz());
        // What the circuit presents on the pins survives, and so does what
        // the UARTs had sent or still had queued (let out rather than cut a
        // last line short) and what the host was still typing.
        bus.gpio.set_levels(self.bus.gpio.levels());
        bus.adc.take_inputs_from(&self.bus.adc);
        for n in 0..2 {
            let old = std::mem::take(&mut self.bus.i2c[n]);
            bus.i2c[n].carry_over(old);
        }
        bus.console = std::mem::take(&mut self.bus.console);
        bus.line_out = std::mem::take(&mut self.bus.line_out);
        for u in &mut self.bus.uart {
            bus.console.extend(u.drain());
        }
        if let Some(ResetKind::Watchdog(timer)) = why {
            bus.system.carry_over_watchdog(&self.bus.system, timer);
        }
        if why.is_some() {
            self.resets
                .push((bus.now, matches!(why, Some(ResetKind::Watchdog(_)))));
        }
        self.bus = bus;
        self.core = Core::new();
        self.halt = None;
        let r = self.bootrom_start();
        if let Err(h) = &r {
            self.halt = Some(h.clone());
        }
        self.bus.service();
        self.systick_due = u64::MAX;
        r
    }

    /// The bootrom's decisions on core 0 (datasheet §2.8.1): a watchdog boot
    /// request, else boot2 from flash.
    fn bootrom_start(&mut self) -> Result<(), Halt> {
        self.bus.system.stop_watchdog();
        let s = &self.bus.system;
        let magic = s.scratch(4);
        let entry = s.scratch(6);
        if magic == system::WATCHDOG_BOOT_MAGIC && s.scratch(5) ^ magic.wrapping_neg() == entry {
            let sp = self.bus.system.scratch(7);
            self.core.r[13] = sp;
            self.core.r[15] = entry & !1;
            self.core.r[14] = 0;
            return Ok(());
        }
        if !rom::boot2_valid(&self.bus.flash) {
            return Err(Halt::NoBootableImage);
        }
        let boot2: Vec<u8> = self.bus.flash[..256].to_vec();
        let at = (rom::BOOT2_SRAM - SRAM_BASE) as usize;
        self.bus.sram[at..at + 256].copy_from_slice(&boot2);
        self.core.r[13] = rom::BOOTROM_STACK;
        self.core.r[14] = 0;
        self.core.r[15] = rom::BOOT2_SRAM;
        Ok(())
    }

    fn next_event(&self) -> u64 {
        self.bus.next_event.min(self.systick_due)
    }

    fn service(&mut self) {
        let now = self.bus.now;
        self.core.sync_systick(now);
        self.bus.service();
        self.systick_due = self.core.systick.next_event().unwrap_or(u64::MAX);
    }

    /// Advance `cycles` of `clk_sys`, or less: a run also ends after a
    /// change to a pin watched through [`Rp2040::run_attended`].
    pub fn run(&mut self, cycles: u64) {
        let end = self.bus.now.saturating_add(cycles);
        while self.bus.now < end {
            if self.bus.gpio.take_hit() {
                break;
            }
            if self.halt.is_some() {
                self.bus.now = end;
                break;
            }
            if self.core.systick_changed {
                self.core.systick_changed = false;
                self.systick_due = self.core.systick.next_event().unwrap_or(u64::MAX);
            }
            if self.bus.now >= self.next_event() {
                self.service();
            }
            if let Some(why) = self.bus.reset_request.take() {
                let _ = self.restart(Some(why));
                continue;
            }
            if std::mem::take(&mut self.core.reset_requested) {
                let _ = self.restart(Some(ResetKind::System));
                continue;
            }
            let pc = self.core.r[15];
            if pc < rom::TRAP_END && self.core.wait == Wait::None {
                if let Some(f) = RomFn::at(pc) {
                    match self.rom_call(f) {
                        Ok(c) => self.bus.now += c,
                        Err(h) => self.halt = Some(h),
                    }
                    continue;
                }
            }
            self.core.set_irq_lines(self.bus.lines);
            let c = self.core.step(&mut self.bus);
            if c == 0 {
                if let Some(Stop::Lockup(pc)) = self.core.stop() {
                    self.halt = Some(Halt::Lockup(pc));
                    continue;
                }
                // Waiting: nothing changes until the next event.
                self.bus.now = self.next_event().clamp(self.bus.now + 1, end);
                continue;
            }
            self.bus.now += u64::from(c);
        }
        // The state machines' pin changes up to here, for the pin traces.
        self.bus.pio_catch_up();
    }

    /// Run until `ns` nanoseconds of firmware time have passed since power-on
    /// (or a watched pin changes), following any change of `clk_sys` the
    /// firmware makes on the way.
    pub fn run_until_ns(&mut self, ns: u64) {
        while self.bus.nanos() < ns && self.halt.is_none() {
            // The target cycle at the present rate; if the firmware changes
            // `clk_sys` on the way, the loop goes round again.
            let target = self.bus.clock.cycle_at_ns(ns);
            let before = self.bus.now;
            self.run(target.saturating_sub(before).max(1));
            if self.bus.now < target {
                // A watched pin ended the run early.
                break;
            }
        }
    }

    /// Run until firmware time `until_ns` with parts that answer the program
    /// inside the run ([`crate::pin_device`]) watching the pins in `watch`,
    /// as [`crate::esp32c3::Esp32c3::run_attended`] does. Times here are
    /// nanoseconds since power-on, the unit of [`PadChange::tick`], so they
    /// stay comparable while the firmware changes `clk_sys`. `wake` is called
    /// before the first instruction, after every change to a watched pin
    /// (with the changes since its last call), and at the time it last
    /// asked for; it returns when it next wants to be woken.
    pub fn run_attended(
        &mut self,
        until_ns: u64,
        watch: u32,
        mut wake: impl FnMut(&mut Rp2040, &[PadChange]) -> Option<u64>,
    ) {
        self.bus.gpio.set_watch(watch);
        let mut mark = self.bus.gpio.change_mark();
        let mut next = wake(self, &[]);
        while self.bus.nanos() < until_ns && self.halt.is_none() {
            let now = self.bus.nanos();
            let until = next.map_or(until_ns, |n| n.clamp(now + 1, until_ns));
            self.run_until_ns(until);
            let changes = self.bus.gpio.changes_since(mark).to_vec();
            mark = self.bus.gpio.change_mark();
            next = wake(self, &changes);
        }
        self.bus.gpio.set_watch(0);
    }

    /// Present the circuit's logic levels on the pins (bit n is GPIOn).
    pub fn set_pad_levels(&mut self, levels: u32) {
        // The state machines saw the old levels until now.
        self.bus.pio_catch_up();
        self.bus.gpio.set_levels(levels);
        self.bus.service();
    }

    /// What GPIOn drives now.
    pub fn pad_drive(&self, n: usize) -> PadDrive {
        self.bus.gpio.drive(n)
    }

    /// Every change to what the pins drive since the last call.
    pub fn take_pad_changes(&mut self) -> Vec<PadChange> {
        self.bus.gpio.take_changes()
    }

    /// `clk_sys` now, in Hz.
    pub fn clk_sys_hz(&self) -> u64 {
        self.bus.clock.hz()
    }

    /// Collect what the console has received since the last call: the
    /// UARTs' output.
    pub fn take_console(&mut self) -> Vec<u8> {
        self.bus.service();
        std::mem::take(&mut self.bus.console)
    }

    /// Send bytes to the console, as a terminal would: to the USB serial
    /// port when the firmware has one open, otherwise to the console UART.
    pub fn console_input(&mut self, bytes: &[u8]) {
        if self.bus.usb.open() {
            self.bus.usb.send(bytes);
            self.bus.service();
            return;
        }
        let n = self.bus.console_uart();
        let now = self.bus.now;
        self.bus.uart[n].receive(bytes, now);
        self.bus.service();
    }

    /// UART `n`'s TX and RX pins: the lowest of each that the firmware has
    /// given the UART function.
    pub fn uart_pads(&self, n: usize) -> (Option<usize>, Option<usize>) {
        let pins = self.bus.gpio.pins_with_function(gpio::FUNC_UART);
        let first = |set: &[usize; 4]| set.iter().copied().find(|&p| pins >> p & 1 != 0);
        (first(&UART_TX_PINS[n]), first(&UART_RX_PINS[n]))
    }

    /// UART `n`'s baud rate.
    pub fn uart_baud(&self, n: usize) -> f64 {
        self.bus.uart[n].baud()
    }

    /// The bytes UART `n` has finished sending since the last call.
    pub fn take_line_out(&mut self, n: usize) -> Vec<u8> {
        self.bus.service();
        std::mem::take(&mut self.bus.line_out[n])
    }

    /// Bytes arriving on UART `n`'s RX line, one frame apart from now.
    pub fn line_in(&mut self, n: usize, bytes: &[u8]) {
        let now = self.bus.now;
        self.bus.uart[n].receive(bytes, now);
        self.bus.service();
    }

    /// Which pins share a node in the circuit: bit p of `groups[n]` is set
    /// when pin p is wired to pin n. A pin reads a driving partner at once.
    pub fn set_wired(&mut self, groups: [u32; gpio::PINS]) {
        self.bus.gpio.set_wired(groups);
    }

    /// Present the voltages on GP26..GP29 to the ADC.
    pub fn set_adc_volts(&mut self, volts: [f64; 4]) {
        self.bus.adc.set_volts(volts);
    }

    /// What the circuit has wired to I²C controller `n`'s pins, for the
    /// coming run.
    pub fn set_i2c_bus(&mut self, n: usize, bus: crate::i2c::I2cSnapshot) {
        self.bus.i2c[n].set_bus(bus);
    }

    /// What I²C controller `n` put on the bus since the last call.
    pub fn take_i2c_traffic(&mut self, n: usize) -> Vec<crate::i2c::I2cEvent> {
        self.bus.i2c[n].take_traffic()
    }

    /// The pins I²C controller `n` has for SDA and SCL, when the firmware
    /// has given it both: the lowest GPIO of each role with the I²C function
    /// (GPIO 4k and 4k+1 are I2C0's, 4k+2 and 4k+3 I2C1's; SDA is the even
    /// one).
    pub fn i2c_pads(&self, n: usize) -> Option<(usize, usize)> {
        let pins = self.bus.gpio.pins_with_function(gpio::FUNC_I2C);
        let find = |odd: usize| {
            (0..gpio::PINS).find(|&p| pins >> p & 1 != 0 && p & 1 == odd && (p >> 1) & 1 == n)
        };
        find(0).zip(find(1))
    }
}

#[cfg(test)]
mod tests;

// SPDX-License-Identifier: GPL-2.0-or-later
//! An ESP32-C3 system on chip: an RV32IMC hart, its SRAM, the flash behind
//! the cache MMU, the mask ROM's functions, and the peripherals.
//!
//! This is **not** a port of CircuitJS1, which has no microcontroller. The
//! normative sources are ESP-IDF 5.5's register headers and low-level HAL
//! (`soc/esp32c3/…`, `hal/esp32c3/…`, `esp_rom/…`), the ROM linker scripts
//! that give every ROM function its address, and the ESP32-C3 Technical
//! Reference Manual.
//!
//! # Boot
//!
//! A real chip runs its ROM bootloader, which loads the second-stage
//! bootloader from flash, which maps and loads the application. This model
//! starts at the third step: [`Esp32c3::boot`] reads the partition table,
//! maps the application's flash segments through the MMU, copies its RAM
//! segments, and jumps to the entry point on the ROM's stack — the state the
//! second-stage bootloader hands over.
//!
//! # The ROM
//!
//! The mask ROM is not included. When the program counter lands in the ROM
//! window, the function linked at that address is carried out natively (see
//! `rom`) and control returns to `ra`, as if the ROM code had run. A call to
//! a function the model does not know stops the core with
//! [`Halt::UnimplementedRom`] rather than guessing.
//!
//! # Time
//!
//! One tick is one clock period of a 160 MHz CPU (6.25 ns), and every
//! instruction takes one tick. Peripherals count in ticks too: the system
//! timer's 16 counts per microsecond are 10 ticks each.
//!
//! # Reproducibility
//!
//! Integer arithmetic and fixed tables only: the same flash contents and
//! the same inputs replay the same instruction sequence everywhere.

pub mod efuse;
pub mod firmware;
mod flash;
pub mod flash_chip;
pub mod gpio;
pub mod i2c;
pub mod image;
pub mod intc;
pub mod ledc;
pub mod md5;
pub mod rmt;
mod rom;
pub mod rtc_cntl;
pub mod saradc;
pub mod spi2;
pub mod spi_mem;
pub mod systimer;
pub mod timg;
pub mod uart;
pub mod usj;

pub use flash::{Mmu, DEFAULT_FLASH_SIZE, ERASED, MMU_ENTRIES, MMU_INVALID, PAGE_SIZE};
pub use flash_chip::FlashChip;
pub use gpio::{Gpio, PadChange, PadDrive};
pub use image::{AppImage, ImageError, Partition, Segment};
pub use intc::Intc;
pub use rtc_cntl::RtcCntl;
pub use saradc::SarAdc;
pub use spi_mem::SpiMem;
pub use systimer::Systimer;
pub use timg::Timg;
pub use uart::Uart;
pub use usj::UsbSerialJtag;

use crate::rv32::{Bus, BusFault, Hart, Width};
use std::collections::BTreeMap;

/// Flash-mapped read-only data (`SOC_DROM_LOW`/`SOC_DROM_HIGH`).
pub const DROM_LOW: u32 = 0x3C00_0000;
pub const DROM_HIGH: u32 = 0x3C80_0000;
/// Internal SRAM on the data bus. `SOC_DRAM_LOW` is 0x3FC8_0000; the 16 KiB
/// below it belong to the same SRAM (`SOC_IRAM0_ADDRESS_LOW` is 0x4037_C000
/// on the instruction bus).
pub const SRAM_DBUS_LOW: u32 = 0x3FC7_C000;
pub const SRAM_DBUS_HIGH: u32 = 0x3FCE_0000;
/// The same SRAM on the instruction bus (`SOC_IRAM0_ADDRESS_LOW/HIGH`).
pub const SRAM_IBUS_LOW: u32 = 0x4037_C000;
pub const SRAM_IBUS_HIGH: u32 = 0x403E_0000;
pub const SRAM_SIZE: usize = (SRAM_DBUS_HIGH - SRAM_DBUS_LOW) as usize;
/// The mask ROM's code window (`SOC_IROM_MASK_LOW/HIGH`).
pub const ROM_LOW: u32 = 0x4000_0000;
pub const ROM_HIGH: u32 = 0x4006_0000;
/// The mask ROM's data window (`SOC_DROM_MASK_LOW/HIGH`). Only the parts the
/// application reads are filled in (see `rom::seed_rom_data`); the rest
/// reads as zero.
pub const ROM_DATA_LOW: u32 = 0x3FF0_0000;
pub const ROM_DATA_HIGH: u32 = 0x3FF2_0000;
/// Flash-mapped code (`SOC_IROM_LOW`/`SOC_IROM_HIGH`).
pub const IROM_LOW: u32 = 0x4200_0000;
pub const IROM_HIGH: u32 = 0x4280_0000;
/// RTC fast memory (`SOC_RTC_IRAM_LOW/HIGH`).
pub const RTC_RAM_LOW: u32 = 0x5000_0000;
pub const RTC_RAM_HIGH: u32 = 0x5000_2000;
/// The peripheral window (`SOC_PERIPHERAL_LOW/HIGH`).
pub const PERIPH_LOW: u32 = 0x6000_0000;
pub const PERIPH_HIGH: u32 = 0x6010_0000;
/// `DR_REG_MMU_TABLE`, four bytes per entry.
pub const MMU_TABLE: u32 = 0x600C_5000;
/// `SYSTEM_CPU_INTR_FROM_CPU_0_REG` .. `_3_REG` (`system_reg.h`).
pub const SYSTEM_CPU_INTR_FROM_CPU_0: u32 = 0x600C_0028;
pub const SYSTEM_CPU_INTR_FROM_CPU_3: u32 = 0x600C_0034;
/// `SYSTEM_CPU_PER_CONF_REG` and `SYSTEM_SYSCLK_CONF_REG` (`system_reg.h`):
/// which clock the CPU runs from, and how fast.
pub const SYSTEM_CPU_PER_CONF: u32 = 0x600C_0008;
pub const SYSTEM_SYSCLK_CONF: u32 = 0x600C_0058;
/// `SYSTEM_CPUPERIOD_SEL`, bits 1:0: on the PLL, 0 is 80 MHz and 1 160 MHz.
const CPUPERIOD_SEL: u32 = 3;
/// The reset value of `CPU_PER_CONF`'s other fields: `PLL_FREQ_SEL` (the
/// 480 MHz PLL) and `CPU_WAIT_MODE_FORCE_ON`.
const CPU_PER_CONF_RESET: u32 = 1 << 3 | 1 << 2;
/// `SYSTEM_SOC_CLK_SEL`, bits 11:10 (0 crystal, 1 PLL, 2 RC_FAST), and
/// `SYSTEM_PRE_DIV_CNT`, bits 9:0; the bits above are read-only.
const SOC_CLK_SEL_SHIFT: u32 = 10;
const PRE_DIV_CNT: u32 = 0x3FF;
const SYSCLK_CONF_WRITABLE: u32 = 0xFFF;
/// The crystal, and the RC_FAST oscillator at its nominal frequency, before
/// `PRE_DIV_CNT` divides them.
const XTAL_HZ: u64 = 40_000_000;
const RC_FAST_HZ: u64 = 17_500_000;
/// `WDEV_RND_REG` (`soc/wdev_reg.h`): the random number generator.
pub const WDEV_RND: u32 = 0x6002_60B0;
/// Espressif's machine-mode performance counter CSRs (`riscv/rv_utils.h`):
/// event select, mode (bit 0 counts), and the counter.
pub const CSR_PCER: u16 = 0x7E0;
pub const CSR_PCMR: u16 = 0x7E1;
pub const CSR_PCCR: u16 = 0x7E2;
/// `SOC_ROM_STACK_START`: the stack the bootloaders run on, and so the one
/// the application starts on.
pub const ROM_STACK_START: u32 = 0x3FCD_E710;

/// Ticks per second: a 160 MHz clock.
pub const TICKS_PER_SECOND: u64 = 160_000_000;
pub const TICKS_PER_US: u64 = 160;

/// Why the core stopped executing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Halt {
    /// The program called into the ROM at an address with no model.
    UnimplementedRom(u32),
    /// A ROM function was handed a pointer nothing answers at: the ROM
    /// function's address and the address it could not reach.
    RomAccessFault { function: u32, addr: u32 },
    /// A software reset found no bootable image in flash.
    BootFailed(ImageError),
    /// A program function a ROM function called back did not return: the
    /// ROM function and the callback.
    CallbackRunaway { function: u32, callback: u32 },
}

impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Halt::UnimplementedRom(a) => write!(f, "call to unmodelled ROM function {a:#010x}"),
            Halt::RomAccessFault { function, addr } => {
                write!(f, "ROM function {function:#010x} faulted at {addr:#010x}")
            }
            Halt::BootFailed(e) => write!(f, "reset, and flash no longer boots: {e}"),
            Halt::CallbackRunaway { function, callback } => write!(
                f,
                "ROM function {function:#010x} called {callback:#010x}, which never returned"
            ),
        }
    }
}

/// Reads and writes that reached a peripheral register no model owns, by
/// register address. Bring-up uses this to see what the firmware expects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unmodelled {
    pub reads: u32,
    pub writes: u32,
    pub last_write: u32,
}

/// Everything the hart reaches through its bus.
pub struct SocBus {
    sram: Vec<u8>,
    rtc_ram: Vec<u8>,
    rom_data: Vec<u8>,
    flash: Vec<u8>,
    pub flash_chip: FlashChip,
    pub mmu: Mmu,
    pub intc: Intc,
    pub gpio: Gpio,
    /// SPI0 (the cache's controller) and SPI1 (software's flash access).
    pub spi_mem: [SpiMem; 2],
    pub rtc: RtcCntl,
    pub systimer: Systimer,
    pub timg: [Timg; 2],
    pub uart: [Uart; 2],
    pub usj: UsbSerialJtag,
    pub saradc: SarAdc,
    pub efuse: efuse::Efuse,
    pub ledc: ledc::Ledc,
    pub i2c: i2c::I2c,
    pub rmt: rmt::Rmt,
    pub spi2: spi2::Spi2,
    /// Microvolts on GPIO0..GPIO5, the pads the ADC can sample.
    pad_microvolts: [i32; 6],
    /// The earliest tick at which some peripheral has something to do
    /// (`u64::MAX` when none has). The run loop calls
    /// [`SocBus::service`] when time reaches it.
    next_event: u64,
    /// A reset a peripheral asked for, with the reason the ROM will report.
    reset_request: Option<u32>,
    /// The analog blocks behind the internal I²C bus (`esp_rom_regi2c_*`),
    /// by (block, host, register). The bytes are stored; the ADC's
    /// calibration ground switches are the only bits anything reacts to.
    analog: BTreeMap<(u8, u8, u8), u8>,
    /// The performance counter CSRs: event select, mode, and the counter's
    /// value at `perf_since`.
    perf_event: u32,
    perf_mode: u32,
    perf_base: u32,
    perf_since: u64,
    /// `SYSTEM_CPU_PER_CONF` and `SYSTEM_SYSCLK_CONF`. They choose the rate
    /// the performance counter counts at; the model runs at 160 MHz anyway.
    cpu_per_conf: u32,
    sysclk_conf: u32,
    /// State of the random number generator behind `WDEV_RND_REG`.
    rng: u32,
    /// The ROM's `g_ticks_per_us_pro`: what `ets_get_cpu_frequency` reports.
    /// It does not change how fast the model runs.
    rom_ticks_per_us: u32,
    /// Registers without a model keep the last value written.
    fallback: BTreeMap<u32, u32>,
    unmodelled: BTreeMap<u32, Unmodelled>,
    /// Bytes UART0 has sent — the console — until the host collects them.
    /// Kept here rather than in the UART so a reset does not lose them.
    console: Vec<u8>,
    /// Bytes each UART has finished sending, for the board to put on the
    /// line its TX pad is wired to ([`crate::uart`]).
    line_out: [Vec<u8>; 2],
    /// Ticks since power-on.
    pub now: u64,
}

/// Where the random number generator starts. The chip's generator mixes in
/// radio and ADC noise; this one is a fixed xorshift sequence so a run
/// replays exactly.
const RNG_SEED: u32 = 0x2545_F491;

/// How many bytes a UART's line output keeps for a host not collecting it.
const LINE_OUT_CAPACITY: usize = 16 * 1024;

fn le_get(mem: &[u8], off: usize, width: Width) -> u32 {
    let mut v = 0u32;
    for k in (0..width as usize).rev() {
        v = (v << 8) | mem[off + k] as u32;
    }
    v
}

fn le_put(mem: &mut [u8], off: usize, width: Width, value: u32) {
    for k in 0..width as usize {
        mem[off + k] = (value >> (8 * k)) as u8;
    }
}

fn width_mask(width: Width) -> u32 {
    match width {
        Width::Byte => 0xFF,
        Width::Half => 0xFFFF,
        Width::Word => u32::MAX,
    }
}

impl SocBus {
    fn new() -> Self {
        SocBus {
            sram: vec![0; SRAM_SIZE],
            rtc_ram: vec![0; (RTC_RAM_HIGH - RTC_RAM_LOW) as usize],
            rom_data: vec![0; (ROM_DATA_HIGH - ROM_DATA_LOW) as usize],
            flash: vec![ERASED; DEFAULT_FLASH_SIZE],
            flash_chip: FlashChip::default(),
            mmu: Mmu::default(),
            intc: Intc::default(),
            gpio: Gpio::default(),
            spi_mem: [SpiMem::spi0(), SpiMem::spi1()],
            rtc: RtcCntl::default(),
            systimer: Systimer::default(),
            timg: [Timg::default(), Timg::default()],
            uart: [Uart::rom_console(), Uart::default()],
            usj: UsbSerialJtag::default(),
            saradc: SarAdc::default(),
            efuse: efuse::Efuse::default(),
            ledc: ledc::Ledc::default(),
            i2c: i2c::I2c::default(),
            rmt: rmt::Rmt::default(),
            spi2: spi2::Spi2::default(),
            pad_microvolts: [0; 6],
            next_event: u64::MAX,
            reset_request: None,
            analog: BTreeMap::new(),
            // The application reads the cycle counter (`esp_random`,
            // `esp_cpu_get_cycle_count`) without ever enabling it: the
            // counter is already counting cycles when control is handed over.
            perf_event: 1,
            perf_mode: 1,
            perf_base: 0,
            perf_since: 0,
            // The second-stage bootloader leaves the CPU at 80 MHz on the PLL
            // (`bootloader_clock_configure` runs `rtc_clk_init` for 80 MHz).
            // It keeps a faster clock after a CPU reset, but ESP-IDF's own
            // restart (`esp_restart_noos`) first moves the CPU back to the
            // crystal, so an application always starts at 80 MHz.
            cpu_per_conf: CPU_PER_CONF_RESET,
            sysclk_conf: 1 << SOC_CLK_SEL_SHIFT,
            rng: RNG_SEED,
            rom_ticks_per_us: 80,
            fallback: BTreeMap::new(),
            unmodelled: BTreeMap::new(),
            console: Vec::new(),
            line_out: [Vec::new(), Vec::new()],
            now: 0,
        }
    }

    pub fn flash(&self) -> &[u8] {
        &self.flash
    }

    pub fn unmodelled(&self) -> &BTreeMap<u32, Unmodelled> {
        &self.unmodelled
    }

    /// SRAM offset of an address on either bus.
    fn sram_offset(addr: u32, width: Width) -> Option<usize> {
        let end = addr.checked_add(width as u32)?;
        if addr >= SRAM_IBUS_LOW && end <= SRAM_IBUS_HIGH {
            Some((addr - SRAM_IBUS_LOW) as usize)
        } else if addr >= SRAM_DBUS_LOW && end <= SRAM_DBUS_HIGH {
            Some((addr - SRAM_DBUS_LOW) as usize)
        } else {
            None
        }
    }

    fn in_flash_window(addr: u32) -> bool {
        (DROM_LOW..DROM_HIGH).contains(&addr) || (IROM_LOW..IROM_HIGH).contains(&addr)
    }

    /// A read through the MMU, byte by byte where it crosses a page.
    fn flash_read(&self, addr: u32, width: Width) -> Result<u32, BusFault> {
        let mut v = 0u32;
        for k in (0..width as u32).rev() {
            let off = self.mmu.translate(addr.wrapping_add(k)).ok_or(BusFault)?;
            v = (v << 8) | *self.flash.get(off).ok_or(BusFault)? as u32;
        }
        Ok(v)
    }

    /// Bring every timed peripheral up to `now`, raise or drop the interrupt
    /// sources that follow from it, and work out when to look again.
    pub fn service(&mut self) {
        let now = self.now;
        for (i, t) in self.timg.iter_mut().enumerate() {
            if let Some(kind) = t.update(now) {
                // TG0WDT_SYS_RESET / TG1WDT_SYS_RESET, TG0WDT_CPU_RESET /
                // TG1WDT_CPU_RESET (`rom/rtc.h`).
                let reason = match (i, kind) {
                    (0, timg::WdtReset::System) => 7,
                    (_, timg::WdtReset::System) => 8,
                    (0, timg::WdtReset::Cpu) => 11,
                    (_, timg::WdtReset::Cpu) => 17,
                };
                self.reset_request = Some(reason);
            }
        }
        self.systimer.update(now);
        for u in &mut self.uart {
            u.update(now);
        }
        self.ledc.update(now);
        self.rmt.update(now);
        // SPI samples MISO on the wire as the matrix delivers it, now.
        let gpio = &self.gpio;
        self.spi2.update(now, || gpio.input_signal(spi2::SIG_Q));
        self.route_signals();
        self.i2c.update(now);
        self.usj.update(now);
        // The console is UART0, which the DevKitM-1's USB-to-UART bridge
        // carries, until the program opens a serial port of its own on USB
        // Serial/JTAG ("USB CDC On Boot" makes that `Serial`); from then on it
        // is that port, as on a board whose USB connector is the chip's.
        // ESP-IDF writes its console output to both, so only one is kept.
        let uart = self.uart[0].take_sent();
        let usb = self.usj.take_sent();
        // Whatever the console shows, UART0's bytes also go out on its TX
        // pad, and UART1's only there.
        for (n, sent) in [uart.clone(), self.uart[1].take_sent()]
            .into_iter()
            .enumerate()
        {
            let line = &mut self.line_out[n];
            if line.len() + sent.len() > LINE_OUT_CAPACITY {
                line.clear();
            }
            line.extend(sent);
        }
        self.console.extend(if self.usj.cdc() { usb } else { uart });
        self.sync_interrupts();
        self.reschedule();
    }

    /// Hand peripheral output signals to the GPIO matrix, edge by edge, in
    /// tick order across peripherals.
    fn route_signals(&mut self) {
        let mut edges = self.ledc.take_edges();
        edges.extend(self.rmt.take_edges());
        edges.extend(self.spi2.take_edges());
        edges.sort_by_key(|e| e.0);
        for (tick, signal, level) in edges {
            self.gpio.set_signal(signal, level, tick);
        }
    }

    /// Present each peripheral's interrupt outputs to the matrix.
    fn sync_interrupts(&mut self) {
        let (t0, wdt) = self.timg[0].irq();
        self.intc.set_source(intc::SRC_TG0_T0, t0);
        self.intc.set_source(intc::SRC_TG0_WDT, wdt);
        let (t0, wdt) = self.timg[1].irq();
        self.intc.set_source(intc::SRC_TG1_T0, t0);
        self.intc.set_source(intc::SRC_TG1_WDT, wdt);
        self.intc.set_source(intc::SRC_RTC_CORE, self.rtc.irq());
        self.intc.set_source(intc::SRC_UART0, self.uart[0].irq());
        self.intc.set_source(intc::SRC_UART1, self.uart[1].irq());
        self.intc
            .set_source(intc::SRC_USB_SERIAL_JTAG, self.usj.irq(self.now));
        self.intc.set_source(intc::SRC_GPIO, self.gpio.irq());
        self.intc.set_source(intc::SRC_APB_ADC, self.saradc.irq());
        self.intc.set_source(intc::SRC_LEDC, self.ledc.irq());
        self.intc.set_source(intc::SRC_I2C_EXT0, self.i2c.irq());
        self.intc.set_source(intc::SRC_RMT, self.rmt.irq());
        let [c0, c1, c2] = self.systimer.irq();
        self.intc.set_source(intc::SRC_SYSTIMER_TARGET0, c0);
        self.intc.set_source(intc::SRC_SYSTIMER_TARGET1, c1);
        self.intc.set_source(intc::SRC_SYSTIMER_TARGET2, c2);
    }

    fn reschedule(&mut self) {
        let now = self.now;
        let timers = self.timg.iter().map(|t| t.next_event(now));
        let uarts = self.uart.iter().map(|u| u.next_event());
        let systimer = std::iter::once(self.systimer.next_event(now));
        let ledc = std::iter::once(self.ledc.next_event(now));
        let i2c = std::iter::once(self.i2c.next_event());
        let rmt = std::iter::once(self.rmt.next_event());
        let spi2 = std::iter::once(self.spi2.next_event());
        let usj = std::iter::once(self.usj.next_event(now));
        self.next_event = timers
            .chain(uarts)
            .chain(systimer)
            .chain(ledc)
            .chain(i2c)
            .chain(rmt)
            .chain(spi2)
            .chain(usj)
            .min()
            .unwrap_or(u64::MAX);
    }

    /// A peripheral register read, dispatched to the block that owns it.
    fn register_read(&mut self, reg: u32) -> u32 {
        let off = reg & 0xFFF;
        let now = self.now;
        let block = reg & !0xFFF;
        let modelled = match block {
            intc::BASE => self.intc.read(off),
            // The eFuse controller shares the RTC controller's page.
            rtc_cntl::BASE if off >= efuse::BASE & 0xFFF => {
                self.efuse.read(off - (efuse::BASE & 0xFFF))
            }
            rtc_cntl::BASE => self.rtc.read(off),
            timg::TIMG0_BASE => self.timg[0].read(off, now),
            timg::TIMG1_BASE => self.timg[1].read(off, now),
            uart::UART0_BASE => self.uart[0].read(off),
            uart::UART1_BASE => self.uart[1].read(off),
            usj::BASE => self.usj.read(off, now),
            saradc::BASE => self.saradc.read(off),
            ledc::BASE => self.ledc.read(off, now),
            i2c::BASE => self.i2c.read(off),
            rmt::BASE => self.rmt.read(off),
            spi2::BASE => self.spi2.read(off),
            spi_mem::SPI0_BASE => self.spi_mem[0].read(off),
            spi_mem::SPI1_BASE => self.spi_mem[1].read(off),
            systimer::BASE => self.systimer.read(off),
            gpio::GPIO_BASE => self.gpio.read_gpio(off),
            gpio::IO_MUX_BASE => self.gpio.read_io_mux(off),
            MMU_TABLE if off < 4 * MMU_ENTRIES as u32 => Some(self.mmu.entry((off / 4) as usize)),
            _ => None,
        };
        if let Some(v) = modelled {
            // Reading a receive FIFO can drop its interrupt level.
            if matches!(block, uart::UART0_BASE | uart::UART1_BASE) {
                self.sync_interrupts();
            }
            return v;
        }
        match reg {
            SYSTEM_CPU_PER_CONF => return self.cpu_per_conf,
            SYSTEM_SYSCLK_CONF => return self.sysclk_conf,
            _ => {}
        }
        if reg == WDEV_RND {
            // xorshift32 (Marsaglia, "Xorshift RNGs", 2003): 13, 17, 5.
            let mut x = self.rng;
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            self.rng = x;
            return x;
        }
        self.unmodelled.entry(reg).or_default().reads += 1;
        self.fallback.get(&reg).copied().unwrap_or(0)
    }

    /// A peripheral register write, dispatched to the block that owns it.
    fn register_write(&mut self, reg: u32, v: u32) {
        let off = reg & 0xFFF;
        let now = self.now;
        let block = reg & !0xFFF;
        let modelled = match block {
            intc::BASE => self.intc.write(off, v),
            rtc_cntl::BASE if off >= efuse::BASE & 0xFFF => {
                self.efuse.write(off - (efuse::BASE & 0xFFF), v)
            }
            rtc_cntl::BASE => self.rtc.write(off, v, now),
            timg::TIMG0_BASE => self.timg[0].write(off, v, now),
            timg::TIMG1_BASE => self.timg[1].write(off, v, now),
            uart::UART0_BASE => self.uart[0].write(off, v, now),
            uart::UART1_BASE => self.uart[1].write(off, v, now),
            usj::BASE => self.usj.write(off, v, now),
            saradc::BASE => {
                let grounded = self.adc_grounded();
                self.saradc.write(off, v, &self.pad_microvolts, grounded)
            }
            ledc::BASE => self.ledc.write(off, v, now),
            i2c::BASE => self.i2c.write(off, v, now),
            rmt::BASE => self.rmt.write(off, v, now),
            spi2::BASE => self.spi2.write(off, v, now),
            spi_mem::SPI0_BASE => {
                self.spi_mem[0].write(off, v, &mut self.flash_chip, &mut self.flash)
            }
            spi_mem::SPI1_BASE => {
                self.spi_mem[1].write(off, v, &mut self.flash_chip, &mut self.flash)
            }
            systimer::BASE => self.systimer.write(off, v, now),
            gpio::GPIO_BASE => self.gpio.write_gpio(off, v, now),
            gpio::IO_MUX_BASE => self.gpio.write_io_mux(off, v, now),
            MMU_TABLE if off < 4 * MMU_ENTRIES as u32 => {
                self.mmu.set_entry((off / 4) as usize, v);
                true
            }
            _ => false,
        };
        if modelled {
            // A write can move a deadline or change an interrupt output.
            if block != MMU_TABLE && block != intc::BASE {
                self.service();
            }
            return;
        }
        if reg == SYSTEM_CPU_PER_CONF || reg == SYSTEM_SYSCLK_CONF {
            // The counter has counted at the old frequency until now.
            self.rebase_perf_count();
            if reg == SYSTEM_CPU_PER_CONF {
                self.cpu_per_conf = v;
            } else {
                self.sysclk_conf = v & SYSCLK_CONF_WRITABLE;
            }
            return;
        }
        // SYSTEM_CPU_INTR_FROM_CPU_0..3: software interrupts, level sources
        // 50..53. The register is also plain storage, so fall through.
        if (SYSTEM_CPU_INTR_FROM_CPU_0..=SYSTEM_CPU_INTR_FROM_CPU_3).contains(&reg) {
            let n = ((reg - SYSTEM_CPU_INTR_FROM_CPU_0) / 4) as usize;
            self.intc.set_source(intc::SRC_FROM_CPU_0 + n, v & 1 != 0);
        }
        let log = self.unmodelled.entry(reg).or_default();
        log.writes += 1;
        log.last_write = v;
        self.fallback.insert(reg, v);
    }

    /// Peripheral registers are 32 bits wide; narrower accesses see or
    /// change part of one.
    fn mmio_read(&mut self, addr: u32, width: Width) -> u32 {
        let shift = (addr & 3) * 8;
        (self.register_read(addr & !3) >> shift) & width_mask(width)
    }

    fn mmio_write(&mut self, addr: u32, width: Width, value: u32) {
        let reg = addr & !3;
        let shift = (addr & 3) * 8;
        let v = if width == Width::Word && shift == 0 {
            value
        } else {
            let mask = width_mask(width) << shift;
            (self.register_read(reg) & !mask) | ((value << shift) & mask)
        };
        self.register_write(reg, v);
    }
}

impl Bus for SocBus {
    fn read(&mut self, addr: u32, width: Width) -> Result<u32, BusFault> {
        if let Some(off) = Self::sram_offset(addr, width) {
            return Ok(le_get(&self.sram, off, width));
        }
        if Self::in_flash_window(addr) {
            return self.flash_read(addr, width);
        }
        if (RTC_RAM_LOW..RTC_RAM_HIGH - (width as u32 - 1)).contains(&addr) {
            return Ok(le_get(&self.rtc_ram, (addr - RTC_RAM_LOW) as usize, width));
        }
        if (ROM_DATA_LOW..ROM_DATA_HIGH - (width as u32 - 1)).contains(&addr) {
            return Ok(le_get(
                &self.rom_data,
                (addr - ROM_DATA_LOW) as usize,
                width,
            ));
        }
        if (PERIPH_LOW..PERIPH_HIGH).contains(&addr) {
            return Ok(self.mmio_read(addr, width));
        }
        Err(BusFault)
    }

    fn write(&mut self, addr: u32, width: Width, value: u32) -> Result<(), BusFault> {
        if let Some(off) = Self::sram_offset(addr, width) {
            le_put(&mut self.sram, off, width, value);
            return Ok(());
        }
        if (RTC_RAM_LOW..RTC_RAM_HIGH - (width as u32 - 1)).contains(&addr) {
            le_put(
                &mut self.rtc_ram,
                (addr - RTC_RAM_LOW) as usize,
                width,
                value,
            );
            return Ok(());
        }
        if (PERIPH_LOW..PERIPH_HIGH).contains(&addr) {
            self.mmio_write(addr, width, value);
            return Ok(());
        }
        Err(BusFault)
    }

    fn fetch16(&mut self, addr: u32) -> Result<u16, BusFault> {
        if (IROM_LOW..IROM_HIGH).contains(&addr) {
            return self.flash_read(addr, Width::Half).map(|v| v as u16);
        }
        self.read(addr, Width::Half).map(|v| v as u16)
    }

    /// The performance counter counts cycles of the CPU clock while its mode
    /// enables it and some event is selected. The cycle and instruction
    /// events count alike.
    fn csr_read(&mut self, addr: u16) -> Option<u32> {
        match addr {
            CSR_PCER => Some(self.perf_event),
            CSR_PCMR => Some(self.perf_mode),
            CSR_PCCR => Some(self.perf_count()),
            _ => None,
        }
    }

    fn csr_write(&mut self, addr: u16, value: u32) -> bool {
        match addr {
            CSR_PCER | CSR_PCMR => {
                self.rebase_perf_count();
                if addr == CSR_PCER {
                    self.perf_event = value;
                } else {
                    self.perf_mode = value;
                }
            }
            CSR_PCCR => {
                self.perf_base = value;
                self.perf_since = self.now;
            }
            _ => return false,
        }
        true
    }
}

impl SocBus {
    /// Whether each ADC unit's input is switched to ground for calibration:
    /// `ADC_SAR1_ENCAL_GND` and `ADC_SAR2_ENCAL_GND`, bits 5 and 7 of
    /// register 7 of the `I2C_SAR_ADC` (0x69) block (`regi2c_saradc.h`).
    fn adc_grounded(&self) -> [bool; 2] {
        let reg = self.analog.get(&(0x69, 0, 7)).copied().unwrap_or(0);
        [reg & 1 << 5 != 0, reg & 1 << 7 != 0]
    }

    fn perf_count(&self) -> u32 {
        if self.perf_mode & 1 != 0 && self.perf_event != 0 {
            let cycles = u128::from(self.now - self.perf_since) * u128::from(self.cpu_clock_hz())
                / u128::from(TICKS_PER_SECOND);
            self.perf_base.wrapping_add(cycles as u32)
        } else {
            self.perf_base
        }
    }

    /// Fold what the counter has counted into its base, before something
    /// changes how it counts from here on.
    fn rebase_perf_count(&mut self) {
        self.perf_base = self.perf_count();
        self.perf_since = self.now;
    }

    /// The CPU clock, as `rtc_clk_cpu_freq_get_config` works it out: the
    /// crystal or RC_FAST divided by `PRE_DIV_CNT + 1`, or the PLL at 80 or
    /// 160 MHz.
    fn cpu_clock_hz(&self) -> u64 {
        let divider = u64::from(self.sysclk_conf & PRE_DIV_CNT) + 1;
        match self.sysclk_conf >> SOC_CLK_SEL_SHIFT & 3 {
            0 => XTAL_HZ / divider,
            1 if self.cpu_per_conf & CPUPERIOD_SEL == 1 => 160_000_000,
            1 => 80_000_000,
            _ => RC_FAST_HZ / divider,
        }
    }
}

/// One ESP32-C3.
pub struct Esp32c3 {
    pub hart: Hart,
    pub bus: SocBus,
    halt: Option<Halt>,
    /// What `esp_rom_get_reset_reason` reports for the current run.
    reset_reason: u32,
    /// Resets the chip has done without a power-on, as (tick, `RESET_REASON`
    /// code), newest last; the oldest go past `MAX_RESETS_KEPT`.
    resets: Vec<(u64, u32)>,
}

/// How many resets `Esp32c3::resets` remembers.
pub const MAX_RESETS_KEPT: usize = 16;

impl Default for Esp32c3 {
    fn default() -> Self {
        Self::new()
    }
}

impl Esp32c3 {
    /// A chip with erased flash and nothing running.
    pub fn new() -> Self {
        Esp32c3 {
            hart: Hart::new(),
            bus: SocBus::new(),
            halt: None,
            reset_reason: rom::POWERON_RESET,
            resets: Vec::new(),
        }
    }

    /// Resets since power-on other than power-on itself — software restarts,
    /// watchdogs — as (tick, `RESET_REASON` code), newest last.
    pub fn resets(&self) -> &[(u64, u32)] {
        &self.resets
    }

    pub fn halt(&self) -> Option<&Halt> {
        self.halt.as_ref()
    }

    /// Replace the flash contents with `image`, laid out from offset 0 and
    /// erased beyond its end, then boot.
    pub fn load_flash(&mut self, image: &[u8]) -> Result<AppImage, ImageError> {
        let size = image.len().max(DEFAULT_FLASH_SIZE).next_power_of_two();
        self.bus.flash = vec![ERASED; size];
        self.bus.flash[..image.len()].copy_from_slice(image);
        self.boot()
    }

    /// Power-on reset, then start the application the partition table
    /// names, as the second-stage bootloader would. Flash contents and the
    /// tick count survive.
    pub fn boot(&mut self) -> Result<AppImage, ImageError> {
        self.reset_reason = rom::POWERON_RESET;
        self.resets.clear();
        self.start(false)
    }

    /// A reset of the digital core for `reason` (a `RESET_REASON` code): RTC
    /// fast memory and the RTC `STORE` registers keep their contents, as
    /// they do on the chip.
    fn reset(&mut self, reason: u32) {
        self.reset_reason = reason;
        if self.resets.len() == MAX_RESETS_KEPT {
            self.resets.remove(0);
        }
        self.resets.push((self.bus.now, reason));
        if let Err(e) = self.start(true) {
            self.halt = Some(Halt::BootFailed(e));
        }
    }

    fn start(&mut self, retain_rtc: bool) -> Result<AppImage, ImageError> {
        let mut old = std::mem::replace(&mut self.bus, SocBus::new());
        self.bus.now = old.now;
        // The cycle counter is the CPU's: a reset starts it from zero.
        self.bus.perf_since = old.now;
        self.bus.flash = old.flash;
        // The flash chip is a separate part: its non-volatile status bits
        // survive, as its contents do.
        self.bus.flash_chip = old.flash_chip;
        // Console bytes still queued in UART0 are kept. A CPU reset (the
        // ROM's software_reset_cpu, which ESP-IDF restarts with, after a
        // panic too) leaves the UART sending them; for a whole-system reset
        // this model lets them out as well rather than cut a last line short.
        self.bus.console = old.console;
        self.bus.line_out = old.line_out;
        let queued = old.uart[0].drain();
        if retain_rtc {
            // USB Serial/JTAG stays connected through a reset of the chip:
            // the host still takes what was written, and a program that had
            // the port as its serial port keeps it as the console.
            if !old.usj.cdc() {
                self.bus.console.extend(queued);
            }
            self.bus.usj.carry_over(old.usj);
        } else {
            self.bus.console.extend(queued);
        }
        // The circuit outside survives too: the voltages on the pads, and
        // what is wired to the I²C pads.
        self.bus.pad_microvolts = old.pad_microvolts;
        self.bus.i2c.carry_over(old.i2c);
        if retain_rtc {
            self.bus.rtc_ram = old.rtc_ram;
            self.bus.rtc.retain_from(&old.rtc);
        }
        self.bus.rtc.set_reset_cause(self.reset_reason);
        // The bootloader's `rtc_clk_init` records the 80 MHz APB clock it
        // leaves, as `rtc_clk_apb_freq_update` does: Hz >> 12 in both halves.
        let apb = 80_000_000 >> 12;
        self.bus
            .rtc
            .write(rtc_cntl::STORE5, apb << 16 | apb, self.bus.now);
        self.hart = Hart::new();
        self.halt = None;

        let parts = image::parse_partition_table(&self.bus.flash)?;
        let app_offset = image::boot_partition(&parts)?.offset as usize;
        let app = image::parse_app_image(
            self.bus
                .flash
                .get(app_offset..)
                .ok_or(ImageError::Truncated)?,
        )?;
        for seg in &app.segments {
            let from = app_offset + seg.data_offset;
            if SocBus::in_flash_window(seg.load_addr) {
                self.bus.mmu.map(seg.load_addr, from, seg.len);
                continue;
            }
            // Only RAM segments are copied. esptool pads an image so the code
            // segment lands on a page boundary, with a segment loaded at
            // address 0; the bootloader neither maps nor loads such a segment.
            let ram = |a: u32| {
                SocBus::sram_offset(a, Width::Byte).is_some()
                    || (RTC_RAM_LOW..RTC_RAM_HIGH).contains(&a)
            };
            if !ram(seg.load_addr) {
                continue;
            }
            for k in 0..seg.len {
                let byte = self.bus.flash[from + k] as u32;
                self.bus
                    .write(seg.load_addr + k as u32, Width::Byte, byte)
                    .map_err(|_| ImageError::Truncated)?;
            }
        }
        self.seed_rom_data();
        self.hart.pc = app.entry;
        self.hart.set_x(2, ROM_STACK_START);
        Ok(app)
    }

    /// Advance `ticks` of chip time, or less: a run also ends after anything
    /// that changes a pad watched through [`Esp32c3::run_attended`].
    pub fn run(&mut self, ticks: u64) {
        let end = self.bus.now + ticks;
        while self.bus.now < end {
            if self.bus.gpio.take_hit() {
                break;
            }
            if self.halt.is_some() {
                self.bus.now = end;
                break;
            }
            if self.bus.now >= self.bus.next_event {
                self.bus.service();
            }
            if let Some(reason) = self.bus.reset_request.take() {
                self.reset(reason);
                continue;
            }
            if let Some(line) = self.bus.intc.due() {
                if !self.hart.take_interrupt(line) {
                    // A pending interrupt ends a `wfi` even when `mstatus`
                    // keeps it from being taken.
                    self.hart.wake();
                }
            }
            if self.hart.waiting {
                // Nothing changes until the next peripheral event.
                self.bus.now = self.bus.next_event.clamp(self.bus.now, end);
                continue;
            }
            let pc = self.hart.pc;
            if (ROM_LOW..ROM_HIGH).contains(&pc) {
                self.rom_call(pc);
                continue;
            }
            self.hart.step(&mut self.bus);
            self.bus.now += 1;
        }
    }

    /// Run for `ticks` with something outside the chip in the loop: parts
    /// wired to the pads in `watch` (bit n is GPIOn) that answer the program
    /// inside the run ([`crate::pin_device`]), as [`crate::avr::Avr::run_attended`]
    /// does for the Uno.
    ///
    /// `wake` is called before the first instruction, after every change to
    /// a watched pad (with the changes since its last call, in order), and at
    /// the tick it last asked for, if any. It can present new levels through
    /// [`Esp32c3::set_pad_levels`], and returns when it next wants to be
    /// woken. A ROM delay passes as one step, so a wake-up can land after
    /// the tick asked for; the chip reads nothing while it waits. Returns the
    /// ticks run.
    pub fn run_attended(
        &mut self,
        ticks: u64,
        watch: u32,
        mut wake: impl FnMut(&mut Esp32c3, &[PadChange]) -> Option<u64>,
    ) -> u64 {
        let start = self.bus.now;
        let end = start + ticks;
        self.bus.gpio.set_watch(watch);
        let mut mark = self.bus.gpio.change_mark();
        let mut next = wake(self, &[]);
        while self.bus.now < end {
            let now = self.bus.now;
            let until = next.map_or(end, |n| n.clamp(now + 1, end));
            self.run(until - now);
            let changes = self.bus.gpio.changes_since(mark).to_vec();
            mark = self.bus.gpio.change_mark();
            next = wake(self, &changes);
        }
        self.bus.gpio.set_watch(0);
        self.bus.now - start
    }

    /// Collect what the console port has sent since the last call: UART0,
    /// or USB Serial/JTAG once the program has made it its serial port.
    pub fn take_console(&mut self) -> Vec<u8> {
        self.bus.service();
        std::mem::take(&mut self.bus.console)
    }

    /// Send bytes to the console port's receiver, as a terminal on the other
    /// end would.
    pub fn console_input(&mut self, bytes: &[u8]) {
        let now = self.bus.now;
        if self.bus.usj.cdc() {
            self.bus.usj.receive(bytes);
        } else {
            self.bus.uart[0].receive(bytes, now);
        }
        self.bus.service();
    }

    /// UART `n`'s TX and RX pads, where it has them ([`Gpio::uart_pads`]).
    pub fn uart_pads(&self, n: usize) -> (Option<usize>, Option<usize>) {
        self.bus.gpio.uart_pads(n)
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

    /// Whether the console is on USB Serial/JTAG rather than UART0.
    pub fn console_on_usb(&self) -> bool {
        self.bus.usj.cdc()
    }

    /// Present the outside world's logic levels on the pads (bit n is
    /// GPIOn), as the circuit sees them now. Edges raise GPIO interrupts.
    pub fn set_pad_levels(&mut self, levels: u32) {
        self.bus.gpio.set_levels(levels);
        self.bus.service();
    }

    /// Pads the circuit wires straight to each other (one bit mask per
    /// group), so each reads the others' drive within the coming run.
    pub fn set_pad_links(&mut self, groups: Vec<u32>) {
        self.bus.gpio.set_links(groups);
    }

    /// What the circuit has wired to the I²C controller's pads, for the
    /// coming run.
    pub fn set_i2c_bus(&mut self, bus: crate::i2c::I2cSnapshot) {
        self.bus.i2c.set_bus(bus);
    }

    /// What the I²C controller put on the bus since the last call.
    pub fn take_i2c_traffic(&mut self) -> Vec<crate::i2c::I2cEvent> {
        self.bus.i2c.take_traffic()
    }

    /// The pads the GPIO matrix routes the I²C controller's SDA and SCL to,
    /// when it routes both.
    pub fn i2c_pads(&self) -> Option<(usize, usize)> {
        let sda = self.bus.gpio.pad_for_signal(i2c::SIG_SDA)?;
        let scl = self.bus.gpio.pad_for_signal(i2c::SIG_SCL)?;
        Some((sda, scl))
    }

    /// Present the voltages on GPIO0..GPIO5 to the ADC. They are rounded to
    /// whole microvolts, so a run stays integer from here on.
    pub fn set_pad_voltages(&mut self, volts: [f64; 6]) {
        self.bus.pad_microvolts = volts.map(|v| (v * 1e6).round().clamp(-1e9, 1e9) as i32);
    }

    /// What GPIOn drives now.
    pub fn pad_drive(&self, n: usize) -> PadDrive {
        self.bus.gpio.drive(n)
    }

    /// Every change to what the pads drive since the last call, stamped with
    /// its tick.
    pub fn take_pad_changes(&mut self) -> Vec<PadChange> {
        self.bus.gpio.take_changes()
    }
}

#[cfg(test)]
mod tests;

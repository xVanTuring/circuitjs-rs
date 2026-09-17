// SPDX-License-Identifier: GPL-2.0-or-later
//! The mask ROM's functions, carried out natively.
//!
//! Addresses are from the ROM linker scripts ESP-IDF 5.5.5 links an ESP32-C3
//! application with (`esp32c3.rom.ld`, `esp32c3.rom.libc.ld`,
//! `esp32c3.rom.newlib.ld`, `esp32c3.rom.libgcc.ld`); what each function does
//! is from its declaration in `esp_rom/…/rom/*.h`, from the C standard for
//! the C library, and from the libgcc manual's "Runtime support routines"
//! for the arithmetic helpers.
//!
//! Calling convention (RISC-V ILP32 psABI): arguments in a0..a7, then on the
//! stack; a 64-bit integer or a `double` occupies two registers, low word
//! first; a result comes back the same way in a0 (and a1). Every function
//! here returns to `ra`.
//!
//! Each call takes a rough number of ticks — about the instructions the ROM
//! routine would have executed — so a program's sense of time does not stop
//! while it sits in the ROM. The figures are estimates, not measurements.

use super::md5::{Md5, MD5_IV};
use super::*;

// esp32c3.rom.ld (and the `esp_rom_*` aliases in esp32c3.rom.api.ld)
pub const ESP_ROM_GET_RESET_REASON: u32 = 0x4000_0018;
pub const ESP_ROM_PRINTF: u32 = 0x4000_0040;
pub const ETS_INSTALL_PUTC1: u32 = 0x4000_0044;
pub const ETS_INSTALL_PUTC2: u32 = 0x4000_004C;
pub const ESP_ROM_DELAY_US: u32 = 0x4000_0050;
pub const ETS_APB_BACKUP_INIT_LOCK_FUNC: u32 = 0x4000_0060;
pub const UART_TX_WAIT_IDLE: u32 = 0x4000_0084;
pub const SOFTWARE_RESET: u32 = 0x4000_0090;
pub const SOFTWARE_RESET_CPU: u32 = 0x4000_0094;
pub const CACHE_GET_ICACHE_LINE_SIZE: u32 = 0x4000_04B0;
pub const CACHE_INVALIDATE_ADDR: u32 = 0x4000_04D4;
pub const CACHE_DISABLE_ICACHE: u32 = 0x4000_051C;
pub const CACHE_ENABLE_ICACHE: u32 = 0x4000_0520;
pub const CACHE_SUSPEND_ICACHE: u32 = 0x4000_0524;
pub const CACHE_RESUME_ICACHE: u32 = 0x4000_0528;
pub const CACHE_FREEZE_ICACHE_ENABLE: u32 = 0x4000_052C;
pub const CACHE_FREEZE_ICACHE_DISABLE: u32 = 0x4000_0530;
pub const CACHE_SET_IDROM_MMU_SIZE: u32 = 0x4000_0548;
pub const ETS_GET_CPU_FREQUENCY: u32 = 0x4000_0584;
pub const ETS_UPDATE_CPU_FREQUENCY: u32 = 0x4000_0588;
pub const GPIO_MATRIX_IN: u32 = 0x4000_05A0;
pub const GPIO_MATRIX_OUT: u32 = 0x4000_05A4;
pub const GPIO_PAD_SELECT_GPIO: u32 = 0x4000_05C8;
pub const ESPRV_INTC_INT_SET_PRIORITY: u32 = 0x4000_05E0;
pub const ESPRV_INTC_INT_SET_THRESHOLD: u32 = 0x4000_05E4;
pub const ESPRV_INTC_INT_ENABLE: u32 = 0x4000_05E8;
pub const ESPRV_INTC_INT_DISABLE: u32 = 0x4000_05EC;
pub const ESPRV_INTC_INT_SET_TYPE: u32 = 0x4000_05F0;
pub const INTR_MATRIX_SET: u32 = 0x4000_05F4;
pub const MD5_INIT: u32 = 0x4000_0614;
pub const MD5_UPDATE: u32 = 0x4000_0618;
pub const MD5_FINAL: u32 = 0x4000_061C;
pub const CRC32_LE: u32 = 0x4000_0628;
pub const ETS_EFUSE_GET_SPICONFIG: u32 = 0x4000_071C;
pub const ETS_EFUSE_GET_WP_PAD: u32 = 0x4000_072C;
pub const ESP_COEX_ROM_VERSION_GET: u32 = 0x4000_18AC;
pub const ROM_I2C_READ_REG: u32 = 0x4000_1954;
pub const ROM_I2C_READ_REG_MASK: u32 = 0x4000_1958;
pub const ROM_I2C_WRITE_REG: u32 = 0x4000_195C;
pub const ROM_I2C_WRITE_REG_MASK: u32 = 0x4000_1960;
// esp32c3.rom.libc.ld
pub const ESP_ROM_NEWLIB_INIT_COMMON_MUTEXES: u32 = 0x4000_0350;
pub const MEMSET: u32 = 0x4000_0354;
pub const STRLEN: u32 = 0x4000_0374;
pub const MEMCHR: u32 = 0x4000_03C8;
pub const STRCAT: u32 = 0x4000_03D8;
pub const STRCHR: u32 = 0x4000_03E0;
pub const STRLCPY: u32 = 0x4000_03F0;
pub const DIV: u32 = 0x4000_0428;
pub const QSORT: u32 = 0x4000_0434;
pub const ITOA: u32 = 0x4000_0448;
// esp32c3.rom.newlib.ld
pub const STRTOUL: u32 = 0x4000_0458;
// esp32c3.rom.libgcc.ld: every helper but the complex-number ones
// (`__divdc3`, `__divsc3`, `__muldc3`, `__mulsc3`) and `__udiv_w_sdiv`.
pub const ABSVDI2: u32 = 0x4000_0764;
pub const ABSVSI2: u32 = 0x4000_0768;
pub const ADDDF3: u32 = 0x4000_076C;
pub const ADDSF3: u32 = 0x4000_0770;
pub const ADDVDI3: u32 = 0x4000_0774;
pub const ADDVSI3: u32 = 0x4000_0778;
pub const ASHLDI3: u32 = 0x4000_077C;
pub const ASHRDI3: u32 = 0x4000_0780;
pub const BSWAPDI2: u32 = 0x4000_0784;
pub const BSWAPSI2: u32 = 0x4000_0788;
pub const CLEAR_CACHE: u32 = 0x4000_078C;
pub const CLRSBDI2: u32 = 0x4000_0790;
pub const CLRSBSI2: u32 = 0x4000_0794;
pub const CLZDI2: u32 = 0x4000_0798;
pub const CLZSI2: u32 = 0x4000_079C;
pub const CMPDI2: u32 = 0x4000_07A0;
pub const CTZDI2: u32 = 0x4000_07A4;
pub const CTZSI2: u32 = 0x4000_07A8;
pub const DIVDF3: u32 = 0x4000_07B0;
pub const DIVDI3: u32 = 0x4000_07B4;
pub const DIVSF3: u32 = 0x4000_07BC;
pub const DIVSI3: u32 = 0x4000_07C0;
pub const EQDF2: u32 = 0x4000_07C4;
pub const EQSF2: u32 = 0x4000_07C8;
pub const EXTENDSFDF2: u32 = 0x4000_07CC;
pub const FFSDI2: u32 = 0x4000_07D0;
pub const FFSSI2: u32 = 0x4000_07D4;
pub const FIXDFDI: u32 = 0x4000_07D8;
pub const FIXDFSI: u32 = 0x4000_07DC;
pub const FIXSFDI: u32 = 0x4000_07E0;
pub const FIXSFSI: u32 = 0x4000_07E4;
pub const FIXUNSDFSI: u32 = 0x4000_07E8;
pub const FIXUNSSFDI: u32 = 0x4000_07EC;
pub const FIXUNSSFSI: u32 = 0x4000_07F0;
pub const FLOATDIDF: u32 = 0x4000_07F4;
pub const FLOATDISF: u32 = 0x4000_07F8;
pub const FLOATSIDF: u32 = 0x4000_07FC;
pub const FLOATSISF: u32 = 0x4000_0800;
pub const FLOATUNDIDF: u32 = 0x4000_0804;
pub const FLOATUNDISF: u32 = 0x4000_0808;
pub const FLOATUNSIDF: u32 = 0x4000_080C;
pub const FLOATUNSISF: u32 = 0x4000_0810;
pub const GCC_BCMP: u32 = 0x4000_0814;
pub const GEDF2: u32 = 0x4000_0818;
pub const GESF2: u32 = 0x4000_081C;
pub const GTDF2: u32 = 0x4000_0820;
pub const GTSF2: u32 = 0x4000_0824;
pub const LEDF2: u32 = 0x4000_0828;
pub const LESF2: u32 = 0x4000_082C;
pub const LSHRDI3: u32 = 0x4000_0830;
pub const LTDF2: u32 = 0x4000_0834;
pub const LTSF2: u32 = 0x4000_0838;
pub const MODDI3: u32 = 0x4000_083C;
pub const MODSI3: u32 = 0x4000_0840;
pub const MULDF3: u32 = 0x4000_0848;
pub const MULDI3: u32 = 0x4000_084C;
pub const MULSF3: u32 = 0x4000_0854;
pub const MULSI3: u32 = 0x4000_0858;
pub const MULVDI3: u32 = 0x4000_085C;
pub const MULVSI3: u32 = 0x4000_0860;
pub const NEDF2: u32 = 0x4000_0864;
pub const NEGDF2: u32 = 0x4000_0868;
pub const NEGDI2: u32 = 0x4000_086C;
pub const NEGSF2: u32 = 0x4000_0870;
pub const NEGVDI2: u32 = 0x4000_0874;
pub const NEGVSI2: u32 = 0x4000_0878;
pub const NESF2: u32 = 0x4000_087C;
pub const PARITYSI2: u32 = 0x4000_0880;
pub const POPCOUNTDI2: u32 = 0x4000_0884;
pub const POPCOUNTSI2: u32 = 0x4000_0888;
pub const POWIDF2: u32 = 0x4000_088C;
pub const POWISF2: u32 = 0x4000_0890;
pub const SUBDF3: u32 = 0x4000_0894;
pub const SUBSF3: u32 = 0x4000_0898;
pub const SUBVDI3: u32 = 0x4000_089C;
pub const SUBVSI3: u32 = 0x4000_08A0;
pub const TRUNCDFSF2: u32 = 0x4000_08A4;
pub const UCMPDI2: u32 = 0x4000_08A8;
pub const UDIVDI3: u32 = 0x4000_08AC;
pub const UDIVMODDI4: u32 = 0x4000_08B0;
pub const UDIVSI3: u32 = 0x4000_08B4;
pub const UMODDI3: u32 = 0x4000_08BC;
pub const UMODSI3: u32 = 0x4000_08C0;
pub const UNORDDF2: u32 = 0x4000_08C4;
pub const UNORDSF2: u32 = 0x4000_08C8;

/// Reset reasons (`RESET_REASON` in `esp_rom/…/rom/rtc.h`).
pub const POWERON_RESET: u32 = 1;
pub const RTC_SW_SYS_RESET: u32 = 3;
pub const RTC_SW_CPU_RESET: u32 = 12;

// Registers the GPIO matrix functions write (`gpio_reg.h`, `io_mux_reg.h`).
const GPIO_FUNC0_IN_SEL_CFG: u32 = 0x6000_4154;
const GPIO_FUNC0_OUT_SEL_CFG: u32 = 0x6000_4554;
const GPIO_SIG_IN_SEL: u32 = 1 << 6;
const GPIO_IN_INV_SEL: u32 = 1 << 5;
const GPIO_OUT_INV_SEL: u32 = 1 << 8;
const GPIO_OEN_INV_SEL: u32 = 1 << 10;
/// `SOC_GPIO_PIN_COUNT`.
const GPIO_PIN_COUNT: u32 = 22;
/// `IO_MUX_GPIOn_REG` is `REG_IO_MUX_BASE + 4 + 4n`; `MCU_SEL` is bits 14:12.
const IO_MUX_GPIO0: u32 = 0x6000_9004;
const MCU_SEL_MASK: u32 = 7 << 12;
const PIN_FUNC_GPIO: u32 = 1;
/// `ESP_ROM_EFUSE_FLASH_DEFAULT_SPI` and the "no WP pin" answer.
const EFUSE_FLASH_DEFAULT_SPI: u32 = 0;
const EFUSE_NO_WP_PAD: u32 = 0x3F;
/// The ICache line size an ESP32-C3 reports: 32 bytes.
const ICACHE_LINE_SIZE: u32 = 32;
/// Analog status flags that report a finished calibration or a locked PLL,
/// by (block, host, register): they read as set, since nothing analog is
/// simulated and every calibration "succeeds" at once.
/// `I2C_ULP_O_DONE_FLAG` / `I2C_ULP_BG_O_DONE_FLAG` (`regi2c_lp_bias.h`:
/// block 0x61, register 3, bits 0 and 3) and `I2C_BBPLL_OR_CAL_END` /
/// `I2C_BBPLL_OR_LOCK` (`regi2c_bbpll.h`: block 0x66, register 8, bits 6
/// and 7).
const ANALOG_DONE: [((u8, u8, u8), u8); 2] = [((0x61, 0, 3), 0x09), ((0x66, 0, 8), 0xC0)];

/// The flat cost of a call, before any per-byte work.
const CALL_TICKS: u64 = 16;

// ROM variables in the ROM's own RAM (esp32c3.rom.ld), which the ROM fills
// in while it boots and the application reads.
/// `esp_rom_spiflash_legacy_data_t *rom_spiflash_legacy_data`.
pub const ROM_SPIFLASH_LEGACY_DATA: u32 = 0x3FCD_FFF0;
/// `g_usb_print` and `g_uart_print`: which consoles the ROM prints to.
pub const G_USB_PRINT: u32 = 0x3FCD_FFD0;
pub const G_UART_PRINT: u32 = 0x3FCD_FFD1;
/// Where the model keeps the structure `rom_spiflash_legacy_data` points
/// at: ROM-owned RAM (above the application's DRAM, `memory.ld`) that no
/// ROM symbol claims.
pub const LEGACY_DATA_AT: u32 = 0x3FCD_FE00;
/// `const ets_rom_layout_t *ets_rom_layout_p`, in the ROM's data window, and
/// where the model puts the table.
pub const ETS_ROM_LAYOUT_P: u32 = 0x3FF1_FFFC;
pub const ROM_LAYOUT_AT: u32 = 0x3FF1_F000;
/// Where the ROM's reserved RAM begins: the application's DRAM ends there
/// (`dram0_0_seg` in `memory.ld` stops at 0x403C_E710 on the instruction
/// bus, 0x3FCC_E710 on the data bus).
pub const ROM_RESERVED_START: u32 = 0x3FCC_E710;
/// The ROM's stack: `SOC_ROM_STACK_START` less `SOC_ROM_STACK_SIZE`.
pub const ROM_STACK_BOTTOM: u32 = 0x3FCD_C710;
/// Where the model keeps the string `esp_coex_rom_version_get` returns. The
/// application only prints it.
pub const COEX_VERSION_AT: u32 = 0x3FF1_F100;
const COEX_VERSION: &[u8] = b"sim\0";

/// A return address in the ROM window that no ROM function occupies: a
/// program function called back from a ROM function (`qsort`'s comparator)
/// returns here, and the model takes over again.
pub const CALLBACK_RETURN: u32 = 0x4005_FFF0;
/// Instructions a callback may run before the model gives up on it.
const CALLBACK_LIMIT: u64 = 10_000_000;

const A0: usize = 10;
const RA: usize = 1;
const SP: usize = 2;

/// The C locale's `isspace`.
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

impl Esp32c3 {
    /// Fill in the ROM variables the ROM and the second-stage bootloader
    /// leave for the application.
    ///
    /// `rom_spiflash_legacy_data` points at the flash parameters
    /// (`esp_rom_spiflash.h`): `esp_rom_spiflash_chip_t` — device ID
    /// (manufacturer << 16 | type << 8 | capacity, as
    /// `bootloader_read_flash_id` assembles it), chip size, 64 KiB block,
    /// 4 KiB sector, 256-byte page, status mask 0xFFFF — then the three
    /// `dummy_len_plus` bytes (no extra dummy cycles) and `sig_matrix`.
    pub(super) fn seed_rom_data(&mut self) {
        let [mfr, kind, cap] = flash_chip::JEDEC_ID;
        let device_id = (mfr as u32) << 16 | (kind as u32) << 8 | cap as u32;
        let chip = [
            device_id,
            self.bus.flash.len() as u32,
            0x1_0000,
            0x1000,
            0x100,
            0xFFFF,
        ];
        let at = LEGACY_DATA_AT;
        for (i, v) in chip.iter().enumerate() {
            let _ = self.bus.write(at + 4 * i as u32, Width::Word, *v);
        }
        let _ = self.bus.write(at + 24, Width::Word, 0);
        let _ = self.bus.write(ROM_SPIFLASH_LEGACY_DATA, Width::Word, at);
        let _ = self.bus.write(G_USB_PRINT, Width::Byte, 1);
        let _ = self.bus.write(G_UART_PRINT, Width::Byte, 1);

        // `ets_rom_layout_t` (`rom/rom_layout.h`) starts with the shared
        // stack area, the start of the ROM's reserved RAM, and the stack's
        // sentry and top for each core; the heap only reads the second.
        let layout = [
            ROM_STACK_BOTTOM,
            ROM_RESERVED_START,
            ROM_STACK_BOTTOM,
            ROM_STACK_START,
            ROM_STACK_BOTTOM,
            ROM_STACK_START,
        ];
        let rom = &mut self.bus.rom_data;
        let put = |rom: &mut Vec<u8>, addr: u32, v: u32| {
            let off = (addr - ROM_DATA_LOW) as usize;
            rom[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };
        for (i, v) in layout.iter().enumerate() {
            put(rom, ROM_LAYOUT_AT + 4 * i as u32, *v);
        }
        put(rom, ETS_ROM_LAYOUT_P, ROM_LAYOUT_AT);
        let at = (COEX_VERSION_AT - ROM_DATA_LOW) as usize;
        rom[at..at + COEX_VERSION.len()].copy_from_slice(COEX_VERSION);
    }

    /// Carry out the ROM function at `addr` and return to `ra`, or halt.
    pub(super) fn rom_call(&mut self, addr: u32) {
        if addr == SOFTWARE_RESET || addr == SOFTWARE_RESET_CPU {
            // These do not return: the chip starts over. A CPU-only reset
            // keeps the peripherals on real silicon; here both restart the
            // whole chip and differ only in the reason reported afterwards.
            let reason = if addr == SOFTWARE_RESET {
                RTC_SW_SYS_RESET
            } else {
                RTC_SW_CPU_RESET
            };
            self.reset(reason);
            self.bus.now += CALL_TICKS;
            return;
        }
        match self.rom_dispatch(addr) {
            Ok(ticks) => {
                self.hart.pc = self.hart.x(RA) & !1;
                self.bus.now += ticks;
            }
            Err(halt) => self.halt = Some(halt),
        }
    }

    fn arg(&self, i: usize) -> u32 {
        self.hart.x(A0 + i)
    }

    fn arg64(&self, i: usize) -> u64 {
        (self.arg(i + 1) as u64) << 32 | self.arg(i) as u64
    }

    fn ret(&mut self, v: u32) {
        self.hart.set_x(A0, v);
    }

    fn ret64(&mut self, v: u64) {
        self.hart.set_x(A0, v as u32);
        self.hart.set_x(A0 + 1, (v >> 32) as u32);
    }

    fn peek8(&mut self, function: u32, addr: u32) -> Result<u8, Halt> {
        self.bus
            .read(addr, Width::Byte)
            .map(|v| v as u8)
            .map_err(|_| Halt::RomAccessFault { function, addr })
    }

    fn peek32(&mut self, function: u32, addr: u32) -> Result<u32, Halt> {
        self.bus
            .read(addr, Width::Word)
            .map_err(|_| Halt::RomAccessFault { function, addr })
    }

    fn poke8(&mut self, function: u32, addr: u32, v: u8) -> Result<(), Halt> {
        self.bus
            .write(addr, Width::Byte, v as u32)
            .map_err(|_| Halt::RomAccessFault { function, addr })
    }

    /// The length of the NUL-terminated string at `s`.
    fn c_strlen(&mut self, function: u32, s: u32) -> Result<u32, Halt> {
        let mut n = 0u32;
        while self.peek8(function, s.wrapping_add(n))? != 0 {
            n += 1;
        }
        Ok(n)
    }

    fn poke32(&mut self, function: u32, addr: u32, v: u32) -> Result<(), Halt> {
        self.bus
            .write(addr, Width::Word, v)
            .map_err(|_| Halt::RomAccessFault { function, addr })
    }

    fn rom_dispatch(&mut self, addr: u32) -> Result<u64, Halt> {
        match addr {
            ESP_ROM_GET_RESET_REASON => self.ret(self.reset_reason),
            ESP_ROM_PRINTF => return self.rom_printf(),
            // Output always goes to the console; which character sink the
            // program installs does not change where the bytes end up.
            ETS_INSTALL_PUTC1 | ETS_INSTALL_PUTC2 => {}
            ESP_ROM_DELAY_US => return Ok(self.arg(0) as u64 * TICKS_PER_US),
            ETS_APB_BACKUP_INIT_LOCK_FUNC | ESP_ROM_NEWLIB_INIT_COMMON_MUTEXES => {}
            // `void uart_tx_wait_idle(uint8_t uart_no)`: returns once the
            // transmitter has sent what is queued, which takes as long as those
            // frames do. `esp_restart` relies on it so that the last lines —
            // a panic report — are out before the chip resets.
            UART_TX_WAIT_IDLE => {
                let now = self.bus.now;
                let idle = match self.arg(0) {
                    n @ 0..=1 => self.bus.uart[n as usize].idle_at(now),
                    _ => now,
                };
                return Ok(CALL_TICKS + (idle - now));
            }
            // The cache is not modelled: mapped flash is always readable,
            // and there is no autoload state to report or restore.
            CACHE_ENABLE_ICACHE
            | CACHE_SET_IDROM_MMU_SIZE
            | CACHE_RESUME_ICACHE
            | CACHE_FREEZE_ICACHE_ENABLE
            | CACHE_FREEZE_ICACHE_DISABLE => {}
            CACHE_DISABLE_ICACHE | CACHE_SUSPEND_ICACHE | CACHE_INVALIDATE_ADDR => self.ret(0),
            CACHE_GET_ICACHE_LINE_SIZE => self.ret(ICACHE_LINE_SIZE),
            ETS_GET_CPU_FREQUENCY => self.ret(self.bus.rom_ticks_per_us),
            ETS_UPDATE_CPU_FREQUENCY => self.bus.rom_ticks_per_us = self.arg(0),
            GPIO_MATRIX_IN => {
                let (gpio, signal, inv) = (self.arg(0), self.arg(1), self.arg(2));
                // A GPIO number past the last pad selects a constant input
                // and bypasses the matrix.
                let mut v = gpio & 0x1F;
                if gpio < GPIO_PIN_COUNT {
                    v |= GPIO_SIG_IN_SEL;
                }
                if inv != 0 {
                    v |= GPIO_IN_INV_SEL;
                }
                self.poke32(addr, GPIO_FUNC0_IN_SEL_CFG + 4 * signal, v)?;
            }
            GPIO_MATRIX_OUT => {
                let (gpio, signal, out_inv, oen_inv) =
                    (self.arg(0), self.arg(1), self.arg(2), self.arg(3));
                if gpio < GPIO_PIN_COUNT {
                    let mut v = signal & 0xFF;
                    if out_inv != 0 {
                        v |= GPIO_OUT_INV_SEL;
                    }
                    if oen_inv != 0 {
                        v |= GPIO_OEN_INV_SEL;
                    }
                    self.poke32(addr, GPIO_FUNC0_OUT_SEL_CFG + 4 * gpio, v)?;
                }
            }
            GPIO_PAD_SELECT_GPIO => {
                let pad = self.arg(0);
                if pad < GPIO_PIN_COUNT {
                    let reg = IO_MUX_GPIO0 + 4 * pad;
                    let v = self.peek32(addr, reg)?;
                    self.poke32(addr, reg, (v & !MCU_SEL_MASK) | PIN_FUNC_GPIO << 12)?;
                }
            }
            ESPRV_INTC_INT_SET_PRIORITY => {
                let (line, prio) = (self.arg(0), self.arg(1));
                let reg = intc::BASE + intc::CPU_INT_PRI_0 + 4 * (line & 31);
                self.poke32(addr, reg, prio)?;
            }
            ESPRV_INTC_INT_SET_THRESHOLD => {
                let v = self.arg(0);
                self.poke32(addr, intc::BASE + intc::CPU_INT_THRESH, v)?;
            }
            ESPRV_INTC_INT_ENABLE | ESPRV_INTC_INT_DISABLE => {
                let reg = intc::BASE + intc::CPU_INT_ENABLE;
                let old = self.peek32(addr, reg)?;
                let mask = self.arg(0);
                let v = if addr == ESPRV_INTC_INT_ENABLE {
                    old | mask
                } else {
                    old & !mask
                };
                self.poke32(addr, reg, v)?;
            }
            ESPRV_INTC_INT_SET_TYPE => {
                // `enum intr_type`: 0 level, 1 edge.
                let (line, edge) = (self.arg(0) & 31, self.arg(1) != 0);
                let reg = intc::BASE + intc::CPU_INT_TYPE;
                let old = self.peek32(addr, reg)?;
                let v = if edge {
                    old | 1 << line
                } else {
                    old & !(1 << line)
                };
                self.poke32(addr, reg, v)?;
            }
            INTR_MATRIX_SET => {
                // `intr_matrix_set(cpu_no, model_num, intr_num)`.
                let (source, line) = (self.arg(1), self.arg(2));
                if (source as usize) < intc::SOURCES {
                    self.poke32(addr, intc::BASE + 4 * source, line)?;
                }
            }
            MD5_INIT => {
                let ctx = self.arg(0);
                let m = Md5 {
                    state: MD5_IV,
                    ..Md5::default()
                };
                self.md5_store(addr, ctx, &m)?;
            }
            MD5_UPDATE => {
                let (ctx, buf, len) = (self.arg(0), self.arg(1), self.arg(2));
                let mut m = self.md5_load(addr, ctx)?;
                let mut data = Vec::with_capacity(len as usize);
                for k in 0..len {
                    data.push(self.peek8(addr, buf.wrapping_add(k))?);
                }
                m.update(&data);
                self.md5_store(addr, ctx, &m)?;
                return Ok(CALL_TICKS + len as u64 * 8);
            }
            MD5_FINAL => {
                let (digest, ctx) = (self.arg(0), self.arg(1));
                let mut m = self.md5_load(addr, ctx)?;
                let d = m.finish();
                for (k, b) in d.iter().enumerate() {
                    self.poke8(addr, digest.wrapping_add(k as u32), *b)?;
                }
                // The ROM wipes the context afterwards.
                self.md5_store(addr, ctx, &Md5::default())?;
            }
            CRC32_LE => {
                let (crc, buf, len) = (self.arg(0), self.arg(1), self.arg(2));
                let mut c = !crc;
                for k in 0..len {
                    c ^= self.peek8(addr, buf.wrapping_add(k))? as u32;
                    for _ in 0..8 {
                        c = if c & 1 != 0 {
                            (c >> 1) ^ 0xEDB8_8320
                        } else {
                            c >> 1
                        };
                    }
                }
                self.ret(!c);
                return Ok(CALL_TICKS + len as u64 * 4);
            }
            ESP_COEX_ROM_VERSION_GET => self.ret(COEX_VERSION_AT),
            ETS_EFUSE_GET_SPICONFIG => self.ret(EFUSE_FLASH_DEFAULT_SPI),
            ETS_EFUSE_GET_WP_PAD => self.ret(EFUSE_NO_WP_PAD),
            ROM_I2C_READ_REG | ROM_I2C_READ_REG_MASK => {
                let key = (self.arg(0) as u8, self.arg(1) as u8, self.arg(2) as u8);
                let status = ANALOG_DONE
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map_or(0, |(_, bits)| *bits);
                let v = (self.bus.analog.get(&key).copied().unwrap_or(0) | status) as u32;
                if addr == ROM_I2C_READ_REG {
                    self.ret(v);
                } else {
                    let (msb, lsb) = (self.arg(3) & 7, self.arg(4) & 7);
                    self.ret((v >> lsb) & field_mask(msb, lsb));
                }
            }
            ROM_I2C_WRITE_REG => {
                let key = (self.arg(0) as u8, self.arg(1) as u8, self.arg(2) as u8);
                self.bus.analog.insert(key, self.arg(3) as u8);
            }
            ROM_I2C_WRITE_REG_MASK => {
                let key = (self.arg(0) as u8, self.arg(1) as u8, self.arg(2) as u8);
                let (msb, lsb, data) = (self.arg(3) & 7, self.arg(4) & 7, self.arg(5));
                let mask = field_mask(msb, lsb) << lsb;
                let old = self.bus.analog.get(&key).copied().unwrap_or(0) as u32;
                let v = (old & !mask) | ((data << lsb) & mask);
                self.bus.analog.insert(key, v as u8);
            }
            MEMSET => {
                let (s, c, n) = (self.arg(0), self.arg(1) as u8, self.arg(2));
                for k in 0..n {
                    self.poke8(addr, s.wrapping_add(k), c)?;
                }
                return Ok(CALL_TICKS + n as u64 / 4);
            }
            STRLEN => {
                let n = self.c_strlen(addr, self.arg(0))?;
                self.ret(n);
                return Ok(CALL_TICKS + n as u64 * 2);
            }
            MEMCHR => {
                let (s, c, n) = (self.arg(0), self.arg(1) as u8, self.arg(2));
                let mut found = 0;
                for k in 0..n {
                    if self.peek8(addr, s.wrapping_add(k))? == c {
                        found = s.wrapping_add(k);
                        break;
                    }
                }
                self.ret(found);
            }
            STRCAT => {
                let (dst, src) = (self.arg(0), self.arg(1));
                let end = dst.wrapping_add(self.c_strlen(addr, dst)?);
                let n = self.c_strlen(addr, src)?;
                for k in 0..=n {
                    let b = self.peek8(addr, src.wrapping_add(k))?;
                    self.poke8(addr, end.wrapping_add(k), b)?;
                }
                self.ret(dst);
            }
            STRCHR => {
                let (s, c) = (self.arg(0), self.arg(1) as u8);
                let mut at = s;
                let found = loop {
                    let b = self.peek8(addr, at)?;
                    if b == c {
                        break at;
                    }
                    if b == 0 {
                        break 0;
                    }
                    at = at.wrapping_add(1);
                };
                self.ret(found);
            }
            STRLCPY => {
                let (dst, src, size) = (self.arg(0), self.arg(1), self.arg(2));
                let n = self.c_strlen(addr, src)?;
                if size > 0 {
                    let copy = n.min(size - 1);
                    for k in 0..copy {
                        let b = self.peek8(addr, src.wrapping_add(k))?;
                        self.poke8(addr, dst.wrapping_add(k), b)?;
                    }
                    self.poke8(addr, dst.wrapping_add(copy), 0)?;
                }
                self.ret(n);
            }
            DIV => {
                // `div_t` is two ints: returned in a0 and a1.
                let (n, d) = (self.arg(0) as i32, self.arg(1) as i32);
                let (q, r) = if d == 0 {
                    (0, n)
                } else {
                    (n.wrapping_div(d), n.wrapping_rem(d))
                };
                self.ret64((r as u32 as u64) << 32 | q as u32 as u64);
            }
            ITOA => {
                let (value, s, base) = (self.arg(0), self.arg(1), self.arg(2));
                let text = itoa(value as i32, base);
                match text {
                    Some(t) => {
                        for (k, b) in t.bytes().chain(std::iter::once(0)).enumerate() {
                            self.poke8(addr, s.wrapping_add(k as u32), b)?;
                        }
                        self.ret(s);
                    }
                    None => {
                        self.poke8(addr, s, 0)?;
                        self.ret(0);
                    }
                }
            }
            STRTOUL => return self.rom_strtoul(),
            QSORT => return self.rom_qsort(),
            ABSVDI2..=UNORDSF2 => return self.rom_libgcc(addr),
            _ => return Err(Halt::UnimplementedRom(addr)),
        }
        Ok(CALL_TICKS)
    }

    /// The libgcc runtime helpers. Integer division by zero, which the C
    /// standard leaves undefined, answers as the RISC-V `div`/`rem`
    /// instructions do: an all-ones quotient and the dividend as remainder.
    /// The overflow-trapping variants (`__addvsi3` and so on) wrap instead
    /// of aborting.
    fn rom_libgcc(&mut self, addr: u32) -> Result<u64, Halt> {
        let (a32, b32) = (self.arg(0), self.arg(1));
        let (a64, b64) = (self.arg64(0), self.arg64(2));
        let (fa, fb) = (self.float(0), self.float(1));
        let (da, db) = (self.double(0), self.double(2));
        enum R {
            W(u32),
            L(u64),
        }
        use R::{L, W};
        let r = match addr {
            ABSVSI2 => W((a32 as i32).wrapping_abs() as u32),
            ABSVDI2 => L((a64 as i64).wrapping_abs() as u64),
            ADDVSI3 => W(a32.wrapping_add(b32)),
            ADDVDI3 => L(a64.wrapping_add(b64)),
            SUBVSI3 => W(a32.wrapping_sub(b32)),
            SUBVDI3 => L(a64.wrapping_sub(b64)),
            MULSI3 | MULVSI3 => W(a32.wrapping_mul(b32)),
            MULDI3 | MULVDI3 => L(a64.wrapping_mul(b64)),
            NEGVSI2 => W(a32.wrapping_neg()),
            NEGDI2 | NEGVDI2 => L(a64.wrapping_neg()),
            // A 64-bit value and an int shift count: a0, a1, a2.
            ASHLDI3 => L(a64.wrapping_shl(self.arg(2))),
            LSHRDI3 => L(a64.wrapping_shr(self.arg(2))),
            ASHRDI3 => L((a64 as i64).wrapping_shr(self.arg(2)) as u64),
            BSWAPSI2 => W(a32.swap_bytes()),
            BSWAPDI2 => L(a64.swap_bytes()),
            CLZSI2 => W(a32.leading_zeros()),
            CLZDI2 => W(a64.leading_zeros()),
            CTZSI2 => W(a32.trailing_zeros()),
            CTZDI2 => W(a64.trailing_zeros()),
            CLRSBSI2 => W((a32 ^ ((a32 as i32 >> 31) as u32)).leading_zeros() - 1),
            CLRSBDI2 => W((a64 ^ ((a64 as i64 >> 63) as u64)).leading_zeros() - 1),
            FFSSI2 => W(if a32 == 0 {
                0
            } else {
                a32.trailing_zeros() + 1
            }),
            FFSDI2 => W(if a64 == 0 {
                0
            } else {
                a64.trailing_zeros() + 1
            }),
            PARITYSI2 => W(a32.count_ones() & 1),
            POPCOUNTSI2 => W(a32.count_ones()),
            POPCOUNTDI2 => W(a64.count_ones()),
            // 0, 1, 2 for less, equal, greater.
            CMPDI2 => W(((a64 as i64).cmp(&(b64 as i64)) as i32 + 1) as u32),
            UCMPDI2 => W((a64.cmp(&b64) as i32 + 1) as u32),
            DIVSI3 => W(match b32 {
                0 => u32::MAX,
                _ => (a32 as i32).wrapping_div(b32 as i32) as u32,
            }),
            MODSI3 => W(match b32 {
                0 => a32,
                _ => (a32 as i32).wrapping_rem(b32 as i32) as u32,
            }),
            UDIVSI3 => W(a32.checked_div(b32).unwrap_or(u32::MAX)),
            UMODSI3 => W(a32.checked_rem(b32).unwrap_or(a32)),
            DIVDI3 => L(match b64 {
                0 => u64::MAX,
                _ => (a64 as i64).wrapping_div(b64 as i64) as u64,
            }),
            MODDI3 => L(match b64 {
                0 => a64,
                _ => (a64 as i64).wrapping_rem(b64 as i64) as u64,
            }),
            UDIVDI3 => L(a64.checked_div(b64).unwrap_or(u64::MAX)),
            UMODDI3 => L(a64.checked_rem(b64).unwrap_or(a64)),
            UDIVMODDI4 => {
                let rem = self.arg(4);
                if rem != 0 {
                    let r = a64.checked_rem(b64).unwrap_or(a64);
                    for (k, word) in [r as u32, (r >> 32) as u32].into_iter().enumerate() {
                        let at = rem.wrapping_add(4 * k as u32);
                        self.bus.write(at, Width::Word, word).map_err(|_| {
                            Halt::RomAccessFault {
                                function: addr,
                                addr: at,
                            }
                        })?;
                    }
                }
                L(a64.checked_div(b64).unwrap_or(u64::MAX))
            }
            GCC_BCMP => {
                // `int __gcc_bcmp(const void *, const void *, size_t)`: the
                // difference of the first unequal bytes.
                let n = self.arg(2);
                let mut r = 0i32;
                for k in 0..n {
                    let x = self.peek8(addr, a32.wrapping_add(k))?;
                    let y = self.peek8(addr, b32.wrapping_add(k))?;
                    if x != y {
                        r = x as i32 - y as i32;
                        break;
                    }
                }
                self.ret(r as u32);
                return Ok(CALL_TICKS + n as u64 * 4);
            }
            CLEAR_CACHE => W(a32),
            ADDSF3 => W((fa + fb).to_bits()),
            SUBSF3 => W((fa - fb).to_bits()),
            MULSF3 => W((fa * fb).to_bits()),
            DIVSF3 => W((fa / fb).to_bits()),
            NEGSF2 => W((-fa).to_bits()),
            ADDDF3 => L((da + db).to_bits()),
            SUBDF3 => L((da - db).to_bits()),
            MULDF3 => L((da * db).to_bits()),
            DIVDF3 => L((da / db).to_bits()),
            NEGDF2 => L((-da).to_bits()),
            EQDF2 | NEDF2 | GEDF2 | GTDF2 | LTDF2 | LEDF2 | UNORDDF2 => {
                W(compare_df(addr, da, db) as u32)
            }
            // The single-precision comparisons answer as the double ones do
            // on the same values; widening keeps order and NaN.
            EQSF2 | NESF2 | GESF2 | GTSF2 | LTSF2 | LESF2 | UNORDSF2 => {
                let which = match addr {
                    EQSF2 => EQDF2,
                    NESF2 => NEDF2,
                    GESF2 => GEDF2,
                    GTSF2 => GTDF2,
                    LTSF2 => LTDF2,
                    LESF2 => LEDF2,
                    _ => UNORDDF2,
                };
                W(compare_df(which, fa as f64, fb as f64) as u32)
            }
            EXTENDSFDF2 => L((fa as f64).to_bits()),
            TRUNCDFSF2 => W((da as f32).to_bits()),
            FIXSFSI => W(fix_df_si(fa as f64) as u32),
            FIXDFSI => W(fix_df_si(da) as u32),
            FIXSFDI => L(fix_df_di(fa as f64) as u64),
            FIXDFDI => L(fix_df_di(da) as u64),
            FIXUNSSFSI => W(fixuns_df_si(fa as f64)),
            FIXUNSDFSI => W(fixuns_df_si(da)),
            FIXUNSSFDI => L(fixuns_df_di(fa as f64)),
            // Integer to floating point rounds to nearest, ties to even.
            FLOATSISF => W((a32 as i32 as f32).to_bits()),
            FLOATSIDF => L((a32 as i32 as f64).to_bits()),
            FLOATUNSISF => W((a32 as f32).to_bits()),
            FLOATUNSIDF => L((a32 as f64).to_bits()),
            FLOATDISF => W((a64 as i64 as f32).to_bits()),
            FLOATDIDF => L((a64 as i64 as f64).to_bits()),
            FLOATUNDISF => W((a64 as f32).to_bits()),
            FLOATUNDIDF => L((a64 as f64).to_bits()),
            // A double in a0/a1 and an int in a2; a float in a0 and an int
            // in a1.
            POWIDF2 => L(powi(da, self.arg(2) as i32).to_bits()),
            POWISF2 => W(powi(fa, b32 as i32).to_bits()),
            _ => return Err(Halt::UnimplementedRom(addr)),
        };
        match r {
            W(v) => self.ret(v),
            L(v) => self.ret64(v),
        }
        Ok(CALL_TICKS)
    }

    /// Call the program's function at `func` with `args` in a0.., as a ROM
    /// function calling back would, and return its a0. The hart's registers
    /// and `pc` are put back afterwards, so the ROM function in progress is
    /// undisturbed. The callback runs with interrupts held off — it is a
    /// short helper like a comparator — and it may call the ROM in turn.
    fn call_guest(&mut self, function: u32, func: u32, args: &[u32]) -> Result<u32, Halt> {
        let saved: Vec<u32> = (0..32).map(|i| self.hart.x(i)).collect();
        let saved_pc = self.hart.pc;
        for (i, a) in args.iter().enumerate() {
            self.hart.set_x(A0 + i, *a);
        }
        self.hart.set_x(RA, CALLBACK_RETURN);
        self.hart.pc = func;
        let mut steps = 0;
        while self.hart.pc != CALLBACK_RETURN {
            if self.halt.is_some() {
                return Err(self.halt.take().unwrap_or(Halt::UnimplementedRom(func)));
            }
            if steps >= CALLBACK_LIMIT {
                return Err(Halt::CallbackRunaway {
                    function,
                    callback: func,
                });
            }
            steps += 1;
            if self.bus.now >= self.bus.next_event {
                self.bus.service();
            }
            let pc = self.hart.pc;
            if (ROM_LOW..ROM_HIGH).contains(&pc) {
                self.rom_call(pc);
            } else {
                self.hart.step(&mut self.bus);
                self.bus.now += 1;
            }
        }
        let result = self.hart.x(A0);
        for (i, v) in saved.iter().enumerate() {
            self.hart.set_x(i, *v);
        }
        self.hart.pc = saved_pc;
        Ok(result)
    }

    /// `void qsort(void *base, size_t nmemb, size_t size, int (*compar)(const
    /// void *, const void *))`, as a binary insertion sort. The order of
    /// elements that compare equal may differ from newlib's quicksort;
    /// nothing else can, since `qsort` promises nothing about them.
    fn rom_qsort(&mut self) -> Result<u64, Halt> {
        let f = QSORT;
        let (base, n, size, compar) = (self.arg(0), self.arg(1), self.arg(2), self.arg(3));
        if n < 2 || size == 0 {
            return Ok(CALL_TICKS);
        }
        let elem = |i: u32| base.wrapping_add(i * size);
        let mut tmp = vec![0u8; size as usize];
        for i in 1..n {
            // Find where element i goes among 0..i.
            let (mut lo, mut hi) = (0u32, i);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let c = self.call_guest(f, compar, &[elem(i), elem(mid)])? as i32;
                if c < 0 {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            if lo == i {
                continue;
            }
            for (k, t) in tmp.iter_mut().enumerate() {
                *t = self.peek8(f, elem(i) + k as u32)?;
            }
            // Shift lo..i up by one element, from the top down.
            let mut at = elem(i) + size - 1;
            while at >= elem(lo) + size {
                let b = self.peek8(f, at - size)?;
                self.poke8(f, at, b)?;
                at -= 1;
            }
            for (k, t) in tmp.iter().enumerate() {
                self.poke8(f, elem(lo) + k as u32, *t)?;
            }
        }
        Ok(CALL_TICKS + (n * size) as u64)
    }

    fn double(&self, i: usize) -> f64 {
        f64::from_bits(self.arg64(i))
    }

    fn float(&self, i: usize) -> f32 {
        f32::from_bits(self.arg(i))
    }

    /// `unsigned long strtoul(const char *nptr, char **endptr, int base)`.
    /// `errno` is not set on overflow: it lives in the program's reentrancy
    /// structure, which the ROM model does not reach into.
    fn rom_strtoul(&mut self) -> Result<u64, Halt> {
        let f = STRTOUL;
        let (nptr, endptr, mut base) = (self.arg(0), self.arg(1), self.arg(2));
        let mut at = nptr;
        let mut c = self.peek8(f, at)?;
        while is_space(c) {
            at += 1;
            c = self.peek8(f, at)?;
        }
        let negative = c == b'-';
        if c == b'-' || c == b'+' {
            at += 1;
            c = self.peek8(f, at)?;
        }
        if (base == 0 || base == 16) && c == b'0' {
            let x = self.peek8(f, at + 1)?;
            // "0x" only counts as a prefix when a hex digit follows it.
            if (x == b'x' || x == b'X') && (self.peek8(f, at + 2)? as char).is_ascii_hexdigit() {
                at += 2;
                c = self.peek8(f, at)?;
                base = 16;
            }
        }
        if base == 0 {
            base = if c == b'0' { 8 } else { 10 };
        }
        let mut value: u32 = 0;
        let mut overflow = false;
        let mut any = false;
        loop {
            let digit = match (c as char).to_digit(36) {
                Some(d) if d < base => d,
                _ => break,
            };
            any = true;
            match value.checked_mul(base).and_then(|v| v.checked_add(digit)) {
                Some(v) => value = v,
                None => overflow = true,
            }
            at += 1;
            c = self.peek8(f, at)?;
        }
        let result = if overflow {
            u32::MAX
        } else if negative {
            value.wrapping_neg()
        } else {
            value
        };
        if endptr != 0 {
            let end = if any { at } else { nptr };
            self.bus
                .write(endptr, Width::Word, end)
                .map_err(|_| Halt::RomAccessFault {
                    function: f,
                    addr: endptr,
                })?;
        }
        self.ret(result);
        Ok(CALL_TICKS + (at - nptr) as u64 * 4)
    }

    /// `int esp_rom_printf(const char *fmt, ...)`: the ROM's small printf.
    /// Integer conversions only ("float and long long data are not
    /// supported!", says `esp_rom_sys.h`); variadic arguments come from
    /// a1..a7 and then the caller's stack.
    fn rom_printf(&mut self) -> Result<u64, Halt> {
        let f = ESP_ROM_PRINTF;
        let fmt = self.arg(0);
        let mut next_arg = 1usize;
        let sp = self.hart.x(SP);
        let mut out = Vec::new();
        let mut at = fmt;
        loop {
            let c = self.peek8(f, at)?;
            at += 1;
            if c == 0 {
                break;
            }
            if c != b'%' {
                out.push(c);
                continue;
            }
            let mut left = false;
            let mut zero = false;
            let mut spec = self.peek8(f, at)?;
            while spec == b'-' || spec == b'0' {
                left |= spec == b'-';
                zero |= spec == b'0';
                at += 1;
                spec = self.peek8(f, at)?;
            }
            let mut width = 0usize;
            while spec.is_ascii_digit() {
                width = width * 10 + (spec - b'0') as usize;
                at += 1;
                spec = self.peek8(f, at)?;
            }
            while spec == b'l' || spec == b'h' || spec == b'z' {
                at += 1;
                spec = self.peek8(f, at)?;
            }
            at += 1;
            let mut take = |soc: &mut Self| -> Result<u32, Halt> {
                let i = next_arg;
                next_arg += 1;
                if i < 8 {
                    Ok(soc.arg(i))
                } else {
                    soc.peek32(f, sp.wrapping_add(4 * (i as u32 - 8)))
                }
            };
            let field: Vec<u8> = match spec {
                b'%' => b"%".to_vec(),
                b'c' => vec![take(self)? as u8],
                b'd' | b'i' => (take(self)? as i32).to_string().into_bytes(),
                b'u' => take(self)?.to_string().into_bytes(),
                b'x' => format!("{:x}", take(self)?).into_bytes(),
                b'X' => format!("{:X}", take(self)?).into_bytes(),
                b'p' => format!("0x{:08x}", take(self)?).into_bytes(),
                b's' => {
                    let s = take(self)?;
                    let n = self.c_strlen(f, s)?;
                    let mut v = Vec::with_capacity(n as usize);
                    for k in 0..n {
                        v.push(self.peek8(f, s + k)?);
                    }
                    v
                }
                0 => break,
                other => vec![b'%', other],
            };
            let pad = width.saturating_sub(field.len());
            let numeric = matches!(spec, b'd' | b'i' | b'u' | b'x' | b'X');
            if left {
                out.extend_from_slice(&field);
                out.extend(std::iter::repeat(b' ').take(pad));
            } else if zero && numeric && field.first() == Some(&b'-') {
                out.push(b'-');
                out.extend(std::iter::repeat(b'0').take(pad));
                out.extend_from_slice(&field[1..]);
            } else {
                let fill = if zero && numeric { b'0' } else { b' ' };
                out.extend(std::iter::repeat(fill).take(pad));
                out.extend_from_slice(&field);
            }
        }
        let n = out.len();
        // The ROM's putc waits for FIFO room rather than dropping bytes.
        let now = self.bus.now;
        self.bus.uart[0].transmit_blocking(&out, now);
        self.bus.service();
        self.ret(n as u32);
        Ok(CALL_TICKS + (at - fmt) as u64 * 4 + n as u64 * 8)
    }
}

/// Ones in bits `msb - lsb` .. 0: the width of a `msb:lsb` field.
fn field_mask(msb: u32, lsb: u32) -> u32 {
    if msb < lsb {
        0
    } else {
        (1u32 << (msb - lsb + 1)) - 1
    }
}

impl Esp32c3 {
    fn md5_load(&mut self, function: u32, ctx: u32) -> Result<Md5, Halt> {
        let mut m = Md5::default();
        for i in 0..4 {
            m.state[i] = self.peek32(function, ctx + 4 * i as u32)?;
        }
        for i in 0..2 {
            m.bits[i] = self.peek32(function, ctx + 16 + 4 * i as u32)?;
        }
        for k in 0..64 {
            m.block[k] = self.peek8(function, ctx + 24 + k as u32)?;
        }
        Ok(m)
    }

    fn md5_store(&mut self, function: u32, ctx: u32, m: &Md5) -> Result<(), Halt> {
        for (i, w) in m.state.iter().chain(m.bits.iter()).enumerate() {
            self.poke32(function, ctx + 4 * i as u32, *w)?;
        }
        for (k, b) in m.block.iter().enumerate() {
            self.poke8(function, ctx + 24 + k as u32, *b)?;
        }
        Ok(())
    }
}

/// newlib's `itoa`: base 10 prints a sign, other bases print the bits
/// unsigned; bases outside 2..=36 are refused.
fn itoa(value: i32, base: u32) -> Option<String> {
    if !(2..=36).contains(&base) {
        return None;
    }
    let (negative, mut v) = if base == 10 && value < 0 {
        (true, (value as i64).unsigned_abs() as u32)
    } else {
        (false, value as u32)
    };
    let mut digits = Vec::new();
    loop {
        digits.push(std::char::from_digit(v % base, base).unwrap_or('?'));
        v /= base;
        if v == 0 {
            break;
        }
    }
    if negative {
        digits.push('-');
    }
    Some(digits.iter().rev().collect())
}

/// The libgcc comparison helpers' results. Each is only meaningful against
/// zero in the direction its name suggests, and each picks its "unordered"
/// value so that a comparison involving a NaN is false.
fn compare_df(which: u32, a: f64, b: f64) -> i32 {
    let unordered = a.is_nan() || b.is_nan();
    let order = match a.partial_cmp(&b) {
        Some(std::cmp::Ordering::Less) => -1,
        Some(std::cmp::Ordering::Equal) => 0,
        _ => 1,
    };
    match which {
        UNORDDF2 => unordered as i32,
        EQDF2 | NEDF2 => (unordered || order != 0) as i32,
        GEDF2 | GTDF2 if unordered => -2,
        LTDF2 | LEDF2 if unordered => 2,
        _ => order,
    }
}

/// `__fixdfsi`: truncate toward zero, saturating; a NaN saturates by its sign
/// bit, as libgcc's soft-fp conversion does.
fn fix_df_si(a: f64) -> i32 {
    if a.is_nan() {
        return if a.is_sign_negative() {
            i32::MIN
        } else {
            i32::MAX
        };
    }
    a as i32
}

/// `__fixdfdi`: as [`fix_df_si`], to 64 bits.
fn fix_df_di(a: f64) -> i64 {
    if a.is_nan() {
        return if a.is_sign_negative() {
            i64::MIN
        } else {
            i64::MAX
        };
    }
    a as i64
}

/// `__fixunsdfsi`: truncate toward zero; negative values give 0 and values
/// too large (a positive NaN included) give `u32::MAX`.
fn fixuns_df_si(a: f64) -> u32 {
    if a.is_nan() {
        return if a.is_sign_negative() { 0 } else { u32::MAX };
    }
    a as u32
}

/// `__fixunssfdi`: as [`fixuns_df_si`], to 64 bits.
fn fixuns_df_di(a: f64) -> u64 {
    if a.is_nan() {
        return if a.is_sign_negative() { 0 } else { u64::MAX };
    }
    a as u64
}

/// `__powidf2`/`__powisf2`: libgcc's square-and-multiply loop, step for step,
/// so the rounding matches (`libgcc2.c`).
fn powi<T>(x: T, m: i32) -> T
where
    T: Copy + std::ops::Mul<Output = T> + std::ops::Div<Output = T> + From<u8>,
{
    let mut n = m.unsigned_abs();
    let mut x = x;
    let mut y = if n % 2 == 1 { x } else { T::from(1) };
    loop {
        n >>= 1;
        if n == 0 {
            break;
        }
        x = x * x;
        if n % 2 == 1 {
            y = y * x;
        }
    }
    if m < 0 {
        T::from(1) / y
    } else {
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chip with SRAM to play in and `ra` pointing into it.
    fn chip() -> Esp32c3 {
        let mut soc = Esp32c3::new();
        soc.hart.set_x(RA, 0x3FC8_1000);
        soc.hart.set_x(SP, 0x3FC8_8000);
        soc
    }

    const BUF: u32 = 0x3FC8_2000;

    fn call(soc: &mut Esp32c3, f: u32, args: &[u32]) -> u32 {
        for (i, a) in args.iter().enumerate() {
            soc.hart.set_x(A0 + i, *a);
        }
        soc.hart.pc = f;
        soc.rom_call(f);
        assert_eq!(soc.halt(), None, "{f:#x} halted");
        assert_eq!(soc.hart.pc, 0x3FC8_1000, "returns to ra");
        soc.hart.x(A0)
    }

    fn put_str(soc: &mut Esp32c3, at: u32, s: &[u8]) {
        for (k, b) in s.iter().chain(std::iter::once(&0)).enumerate() {
            soc.bus
                .write(at + k as u32, Width::Byte, *b as u32)
                .unwrap();
        }
    }

    fn get_str(soc: &mut Esp32c3, at: u32) -> Vec<u8> {
        let mut v = Vec::new();
        loop {
            let b = soc.bus.read(at + v.len() as u32, Width::Byte).unwrap() as u8;
            if b == 0 {
                return v;
            }
            v.push(b);
        }
    }

    /// The console once a second has passed: printf's bytes go out through
    /// UART0 at 115200 baud, 86.8 µs apiece.
    fn console_later(soc: &mut Esp32c3) -> Vec<u8> {
        soc.bus.now += TICKS_PER_SECOND;
        soc.take_console()
    }

    #[test]
    fn printf_output_takes_uart_time() {
        let mut soc = chip();
        put_str(&mut soc, BUF, b"ab");
        call(&mut soc, ESP_ROM_PRINTF, &[BUF]);
        assert_eq!(soc.take_console(), b"", "nothing has left the wire yet");
        // One frame at the ROM's 115200 baud is 13885 ticks.
        let started = soc.bus.now - CALL_TICKS - 2 * 4 - 2 * 8;
        soc.bus.now = started + 13_885;
        assert_eq!(soc.take_console(), b"a");
        soc.bus.now = started + 2 * 13_885;
        assert_eq!(soc.take_console(), b"b");
    }

    fn printf(args: &[u32], fmt: &[u8]) -> String {
        let mut soc = chip();
        put_str(&mut soc, BUF, fmt);
        let mut all = vec![BUF];
        all.extend_from_slice(args);
        let n = call(&mut soc, ESP_ROM_PRINTF, &all[..all.len().min(8)]);
        let out = String::from_utf8(console_later(&mut soc)).unwrap();
        assert_eq!(n as usize, out.len());
        out
    }

    #[test]
    fn an_unknown_rom_address_halts_the_core() {
        let mut soc = chip();
        soc.rom_call(0x4000_0010);
        assert_eq!(soc.halt(), Some(&Halt::UnimplementedRom(0x4000_0010)));
    }

    #[test]
    fn memset_and_strlen() {
        let mut soc = chip();
        assert_eq!(call(&mut soc, MEMSET, &[BUF, 0x41, 5]), BUF);
        put_str(&mut soc, BUF + 5, b"");
        assert_eq!(call(&mut soc, STRLEN, &[BUF]), 5);
        assert_eq!(get_str(&mut soc, BUF), b"AAAAA");
    }

    #[test]
    fn a_pointer_into_nothing_halts_with_the_bad_address() {
        let mut soc = chip();
        soc.hart.set_x(A0, 0x1000);
        soc.rom_call(STRLEN);
        assert_eq!(
            soc.halt(),
            Some(&Halt::RomAccessFault {
                function: STRLEN,
                addr: 0x1000
            })
        );
    }

    #[test]
    fn string_searches() {
        let mut soc = chip();
        put_str(&mut soc, BUF, b"hello");
        assert_eq!(call(&mut soc, STRCHR, &[BUF, b'l' as u32]), BUF + 2);
        assert_eq!(
            call(&mut soc, STRCHR, &[BUF, 0]),
            BUF + 5,
            "the terminator counts"
        );
        assert_eq!(call(&mut soc, STRCHR, &[BUF, b'z' as u32]), 0);
        assert_eq!(call(&mut soc, MEMCHR, &[BUF, b'o' as u32, 5]), BUF + 4);
        assert_eq!(call(&mut soc, MEMCHR, &[BUF, b'o' as u32, 4]), 0);
        // memchr compares as unsigned char: 0x16F matches 'o' (0x6F).
        assert_eq!(call(&mut soc, MEMCHR, &[BUF, 0x16F, 5]), BUF + 4);
    }

    #[test]
    fn strcat_and_strlcpy() {
        let mut soc = chip();
        put_str(&mut soc, BUF, b"ab");
        put_str(&mut soc, BUF + 0x40, b"cde");
        assert_eq!(call(&mut soc, STRCAT, &[BUF, BUF + 0x40]), BUF);
        assert_eq!(get_str(&mut soc, BUF), b"abcde");
        // strlcpy returns the source length and truncates to size - 1.
        assert_eq!(call(&mut soc, STRLCPY, &[BUF + 0x80, BUF, 4]), 5);
        assert_eq!(get_str(&mut soc, BUF + 0x80), b"abc");
        put_str(&mut soc, BUF + 0xC0, b"xy");
        assert_eq!(call(&mut soc, STRLCPY, &[BUF + 0xC0, BUF, 0]), 5);
        assert_eq!(
            get_str(&mut soc, BUF + 0xC0),
            b"xy",
            "size 0 writes nothing"
        );
    }

    #[test]
    fn div_returns_quotient_and_remainder_in_two_registers() {
        let mut soc = chip();
        assert_eq!(call(&mut soc, DIV, &[(-7i32) as u32, 2]), (-3i32) as u32);
        assert_eq!(soc.hart.x(A0 + 1), (-1i32) as u32);
    }

    #[test]
    fn itoa_signs_base_ten_only() {
        let mut soc = chip();
        assert_eq!(call(&mut soc, ITOA, &[(-42i32) as u32, BUF, 10]), BUF);
        assert_eq!(get_str(&mut soc, BUF), b"-42");
        call(&mut soc, ITOA, &[(-1i32) as u32, BUF, 16]);
        assert_eq!(get_str(&mut soc, BUF), b"ffffffff");
        call(&mut soc, ITOA, &[5, BUF, 2]);
        assert_eq!(get_str(&mut soc, BUF), b"101");
        call(&mut soc, ITOA, &[i32::MIN as u32, BUF, 10]);
        assert_eq!(get_str(&mut soc, BUF), b"-2147483648");
        assert_eq!(call(&mut soc, ITOA, &[5, BUF, 1]), 0);
    }

    #[test]
    fn strtoul_parses_prefixes_signs_and_stops_at_the_first_non_digit() {
        let mut soc = chip();
        let end = BUF + 0x100;
        let cases: &[(&[u8], u32, u32, u32)] = &[
            // text, base, value, consumed
            (b"  123abc", 10, 123, 5),
            (b"0x1F!", 0, 0x1F, 4),
            (b"0x1F", 16, 0x1F, 4),
            (b"017", 0, 0o17, 3),
            (b"-1", 10, u32::MAX, 2),
            (b"4294967296", 10, u32::MAX, 10),
            (b"zz", 36, 35 * 36 + 35, 2),
            // "0x" with no hex digit after it: the "0" is the number.
            (b"0xg", 0, 0, 1),
            (b"abc", 10, 0, 0),
        ];
        for &(text, base, value, consumed) in cases {
            put_str(&mut soc, BUF, text);
            let got = call(&mut soc, STRTOUL, &[BUF, end, base]);
            let stop = soc.bus.read(end, Width::Word).unwrap();
            let shown = String::from_utf8_lossy(text);
            assert_eq!(got, value, "{shown:?} base {base}");
            assert_eq!(stop, BUF + consumed, "{shown:?} end");
        }
    }

    #[test]
    fn printf_formats_integers_strings_and_padding() {
        assert_eq!(printf(&[42, (-5i32) as u32], b"a=%d b=%i"), "a=42 b=-5");
        assert_eq!(printf(&[0xBEEF, 0xBEEF], b"%x %X"), "beef BEEF");
        assert_eq!(printf(&[7, 7], b"[%5d][%-5d]"), "[    7][7    ]");
        assert_eq!(
            printf(&[0xAB, (-3i32) as u32], b"%08x %04d"),
            "000000ab -003"
        );
        assert_eq!(printf(&[3_000_000_000], b"%u %%"), "3000000000 %");
        assert_eq!(printf(&[b'Z' as u32, 1], b"%c%lu"), "Z1");
        assert_eq!(printf(&[0x3FC8_0000], b"%p"), "0x3fc80000");
    }

    #[test]
    fn printf_takes_arguments_past_a7_from_the_stack() {
        let mut soc = chip();
        put_str(&mut soc, BUF, b"%d %d %d %d %d %d %d %d %s");
        put_str(&mut soc, BUF + 0x40, b"end");
        let sp = soc.hart.x(SP);
        soc.bus.write(sp, Width::Word, 8).unwrap();
        soc.bus.write(sp + 4, Width::Word, BUF + 0x40).unwrap();
        call(&mut soc, ESP_ROM_PRINTF, &[BUF, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(console_later(&mut soc), b"1 2 3 4 5 6 7 8 end");
    }

    #[test]
    fn delay_us_takes_that_long() {
        let mut soc = chip();
        call(&mut soc, ESP_ROM_DELAY_US, &[1500]);
        assert_eq!(soc.bus.now, 1500 * 160);
    }

    #[test]
    fn sixty_four_bit_integer_helpers() {
        let mut soc = chip();
        let lo_hi = |v: u64| [v as u32, (v >> 32) as u32];
        let get64 = |soc: &Esp32c3| (soc.hart.x(A0 + 1) as u64) << 32 | soc.hart.x(A0) as u64;
        let a = lo_hi(0x0123_4567_89AB_CDEF);
        // Nine hex digits shift out of either end.
        call(&mut soc, ASHLDI3, &[a[0], a[1], 36]);
        assert_eq!(get64(&soc), 0x9ABC_DEF0_0000_0000);
        call(&mut soc, LSHRDI3, &[a[0], a[1], 36]);
        assert_eq!(get64(&soc), 0x0000_0000_0012_3456);
        call(&mut soc, BSWAPDI2, &[a[0], a[1]]);
        assert_eq!(get64(&soc), 0xEFCD_AB89_6745_2301);
        let b = lo_hi(1_000_000);
        let n = lo_hi(123_456_789_012);
        call(&mut soc, UDIVDI3, &[n[0], n[1], b[0], b[1]]);
        assert_eq!(get64(&soc), 123_456);
        call(&mut soc, UMODDI3, &[n[0], n[1], b[0], b[1]]);
        assert_eq!(get64(&soc), 789_012);
        assert_eq!(call(&mut soc, CLZSI2, &[0x0001_0000]), 15);
        assert_eq!(call(&mut soc, FFSSI2, &[0x0001_0000]), 17);
        assert_eq!(call(&mut soc, FFSSI2, &[0]), 0);
    }

    #[test]
    fn double_arithmetic_is_ieee() {
        let mut soc = chip();
        let d = |v: f64| [v.to_bits() as u32, (v.to_bits() >> 32) as u32];
        let get = |soc: &Esp32c3| {
            f64::from_bits((soc.hart.x(A0 + 1) as u64) << 32 | soc.hart.x(A0) as u64)
        };
        let (a, b) = (d(1.5), d(0.25));
        call(&mut soc, ADDDF3, &[a[0], a[1], b[0], b[1]]);
        assert_eq!(get(&soc), 1.75);
        call(&mut soc, SUBDF3, &[a[0], a[1], b[0], b[1]]);
        assert_eq!(get(&soc), 1.25);
        call(&mut soc, MULDF3, &[a[0], a[1], b[0], b[1]]);
        assert_eq!(get(&soc), 0.375);
        call(&mut soc, DIVDF3, &[a[0], a[1], b[0], b[1]]);
        assert_eq!(get(&soc), 6.0);
        // 0.1 + 0.2 is not 0.3 in binary64, and must not be here either.
        let (x, y) = (d(0.1), d(0.2));
        call(&mut soc, ADDDF3, &[x[0], x[1], y[0], y[1]]);
        assert_eq!(get(&soc).to_bits(), 0x3FD3_3333_3333_3334);
        call(&mut soc, FLOATSIDF, &[(-3i32) as u32]);
        assert_eq!(get(&soc), -3.0);
        call(&mut soc, FLOATUNSIDF, &[u32::MAX]);
        assert_eq!(get(&soc), 4_294_967_295.0);
        call(&mut soc, EXTENDSFDF2, &[0.5f32.to_bits()]);
        assert_eq!(get(&soc), 0.5);
        assert_eq!(
            call(&mut soc, MULSF3, &[1.5f32.to_bits(), 3.0f32.to_bits()]),
            4.5f32.to_bits()
        );
        // 2^24 + 1 is the first integer a float cannot hold: ties to even.
        assert_eq!(
            call(&mut soc, FLOATUNSISF, &[16_777_217]),
            16_777_216f32.to_bits()
        );
    }

    #[test]
    fn double_comparisons_are_false_for_nan_in_the_callers_direction() {
        let nan = f64::NAN;
        for (a, b) in [(1.0, 2.0), (2.0, 1.0), (1.0, 1.0), (nan, 1.0), (0.0, -0.0)] {
            assert_eq!(compare_df(EQDF2, a, b) == 0, a == b, "{a} == {b}");
            assert_eq!(compare_df(NEDF2, a, b) != 0, a != b, "{a} != {b}");
            assert_eq!(compare_df(GTDF2, a, b) > 0, a > b, "{a} > {b}");
            assert_eq!(compare_df(LTDF2, a, b) < 0, a < b, "{a} < {b}");
            assert_eq!(compare_df(LEDF2, a, b) <= 0, a <= b, "{a} <= {b}");
            assert_eq!(compare_df(UNORDDF2, a, b) != 0, a.is_nan() || b.is_nan());
        }
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// MD5 of `parts` fed through separate `MD5Update` calls.
    fn md5_via_rom(parts: &[&[u8]]) -> String {
        let mut soc = chip();
        let ctx = BUF + 0x400;
        call(&mut soc, MD5_INIT, &[ctx]);
        for p in parts {
            for (k, b) in p.iter().enumerate() {
                soc.bus
                    .write(BUF + k as u32, Width::Byte, *b as u32)
                    .unwrap();
            }
            call(&mut soc, MD5_UPDATE, &[ctx, BUF, p.len() as u32]);
        }
        call(&mut soc, MD5_FINAL, &[BUF + 0x200, ctx]);
        let digest: Vec<u8> = (0..16)
            .map(|k| soc.bus.read(BUF + 0x200 + k, Width::Byte).unwrap() as u8)
            .collect();
        let wiped = (0..88).all(|k| soc.bus.read(ctx + k, Width::Byte).unwrap() == 0);
        assert!(wiped, "MD5Final clears the context");
        hex(&digest)
    }

    #[test]
    fn md5_matches_the_rfc_1321_test_suite() {
        assert_eq!(md5_via_rom(&[b""]), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_via_rom(&[b"abc"]), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_via_rom(&[b"message digest"]),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
        let digits: &[u8] =
            b"12345678901234567890123456789012345678901234567890123456789012345678901234567890";
        assert_eq!(md5_via_rom(&[digits]), "57edf4a22be3c955ac49da2e2107b67a");
        // The same 80 bytes in pieces that straddle the 64-byte block.
        assert_eq!(
            md5_via_rom(&[&digits[..3], &digits[3..70], &digits[70..]]),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
        // 56 bytes: the length no longer fits after the 0x80 marker.
        assert_eq!(
            md5_via_rom(&[&[b'a'; 56]]),
            "3b0c8ac703f828b04c6c197006d17218"
        );
    }

    #[test]
    fn crc32_le_is_zlibs_crc32_and_chains() {
        let mut soc = chip();
        put_str(&mut soc, BUF, b"123456789");
        assert_eq!(call(&mut soc, CRC32_LE, &[0, BUF, 9]), 0xCBF4_3926);
        let first = call(&mut soc, CRC32_LE, &[0, BUF, 4]);
        assert_eq!(call(&mut soc, CRC32_LE, &[first, BUF + 4, 5]), 0xCBF4_3926);
    }

    #[test]
    fn regi2c_fields_read_back_through_their_masks() {
        let mut soc = chip();
        // block 0x66, host 0, register 3: write 0b101 into bits 6:4.
        call(&mut soc, ROM_I2C_WRITE_REG, &[0x66, 0, 3, 0x0F]);
        call(
            &mut soc,
            ROM_I2C_WRITE_REG_MASK,
            &[0x66, 0, 3, 6, 4, 0b1101],
        );
        assert_eq!(call(&mut soc, ROM_I2C_READ_REG, &[0x66, 0, 3]), 0x5F);
        assert_eq!(
            call(&mut soc, ROM_I2C_READ_REG_MASK, &[0x66, 0, 3, 6, 4]),
            0b101
        );
        assert_eq!(
            call(&mut soc, ROM_I2C_READ_REG, &[0x66, 1, 3]),
            0,
            "hosts are separate"
        );
    }

    #[test]
    fn interrupt_functions_program_the_matrix() {
        let mut soc = chip();
        call(&mut soc, INTR_MATRIX_SET, &[0, intc::SRC_UART0 as u32, 9]);
        call(&mut soc, ESPRV_INTC_INT_SET_PRIORITY, &[9, 3]);
        call(&mut soc, ESPRV_INTC_INT_SET_THRESHOLD, &[1]);
        call(&mut soc, ESPRV_INTC_INT_ENABLE, &[1 << 9 | 1 << 4]);
        call(&mut soc, ESPRV_INTC_INT_DISABLE, &[1 << 4]);
        call(&mut soc, ESPRV_INTC_INT_SET_TYPE, &[9, 1]);
        call(&mut soc, ESPRV_INTC_INT_SET_TYPE, &[9, 0]);
        let reg =
            |soc: &mut Esp32c3, off: u32| soc.bus.read(intc::BASE + off, Width::Word).unwrap();
        assert_eq!(reg(&mut soc, 4 * intc::SRC_UART0 as u32), 9);
        assert_eq!(reg(&mut soc, intc::CPU_INT_ENABLE), 1 << 9);
        assert_eq!(reg(&mut soc, intc::CPU_INT_TYPE), 0);
        soc.bus.intc.set_source(intc::SRC_UART0, true);
        assert_eq!(soc.bus.intc.due(), Some(9));
    }

    #[test]
    fn gpio_matrix_functions_write_the_routing_registers() {
        let mut soc = chip();
        // U0RXD_IN_IDX (6) from GPIO20, inverted; U0TXD_OUT_IDX (6) to GPIO21.
        call(&mut soc, GPIO_MATRIX_IN, &[20, 6, 1]);
        call(&mut soc, GPIO_MATRIX_OUT, &[21, 6, 0, 1]);
        call(&mut soc, GPIO_PAD_SELECT_GPIO, &[8]);
        let rd = |soc: &mut Esp32c3, a: u32| soc.bus.read(a, Width::Word).unwrap();
        assert_eq!(
            rd(&mut soc, GPIO_FUNC0_IN_SEL_CFG + 4 * 6),
            20 | 1 << 6 | 1 << 5
        );
        assert_eq!(rd(&mut soc, GPIO_FUNC0_OUT_SEL_CFG + 4 * 21), 6 | 1 << 10);
        assert_eq!(rd(&mut soc, IO_MUX_GPIO0 + 4 * 8) & MCU_SEL_MASK, 1 << 12);
        // A constant input (past the last pad) does not go through the matrix.
        call(&mut soc, GPIO_MATRIX_IN, &[0x1F, 7, 0]);
        assert_eq!(rd(&mut soc, GPIO_FUNC0_IN_SEL_CFG + 4 * 7), 0x1F);
    }

    #[test]
    fn qsort_calls_the_programs_comparator_and_leaves_the_caller_intact() {
        use crate::rv32::testutil::{jalr, load, op};
        let mut soc = chip();
        // int cmp(const void *a, const void *b) { return *(u32 *)a - *(u32 *)b; }
        let cmp = 0x4038_0000;
        let code = [
            load(2, 5, 10, 0),     // lw  t0, 0(a0)
            load(2, 6, 11, 0),     // lw  t1, 0(a1)
            op(0x20, 0, 10, 5, 6), // sub a0, t0, t1
            jalr(0, 1, 0),         // ret
        ];
        for (i, w) in code.iter().enumerate() {
            soc.bus.write(cmp + 4 * i as u32, Width::Word, *w).unwrap();
        }
        let values = [5u32, 3, 9, 1, 3, 7];
        for (i, v) in values.iter().enumerate() {
            soc.bus.write(BUF + 4 * i as u32, Width::Word, *v).unwrap();
        }
        soc.hart.set_x(8, 0xABCD); // s0, which the caller expects back
        call(&mut soc, QSORT, &[BUF, values.len() as u32, 4, cmp]);
        let sorted: Vec<u32> = (0..values.len() as u32)
            .map(|i| soc.bus.read(BUF + 4 * i, Width::Word).unwrap())
            .collect();
        assert_eq!(sorted, [1, 3, 3, 5, 7, 9]);
        assert_eq!(soc.hart.x(8), 0xABCD);
        assert!(soc.bus.now > 0, "the comparator's instructions took time");
    }

    #[test]
    fn a_callback_that_never_returns_halts() {
        use crate::rv32::testutil::jal;
        let mut soc = chip();
        let spin = 0x4038_0000;
        soc.bus.write(spin, Width::Word, jal(0, 0)).unwrap();
        for i in 0..2u32 {
            soc.bus.write(BUF + 4 * i, Width::Word, 2 - i).unwrap();
        }
        soc.hart.set_x(A0, BUF);
        soc.hart.set_x(A0 + 1, 2);
        soc.hart.set_x(A0 + 2, 4);
        soc.hart.set_x(A0 + 3, spin);
        soc.rom_call(QSORT);
        assert_eq!(
            soc.halt(),
            Some(&Halt::CallbackRunaway {
                function: QSORT,
                callback: spin
            })
        );
    }

    #[test]
    fn waiting_for_the_uart_to_go_idle_takes_its_frames() {
        let mut soc = chip();
        let frame = soc.bus.uart[0].frame_ticks();
        soc.bus.uart[0].transmit_blocking(b"bye", 0);
        call(&mut soc, UART_TX_WAIT_IDLE, &[0]);
        // Three frames from tick 0, plus the call itself.
        assert_eq!(soc.bus.now, 3 * frame + CALL_TICKS);
        soc.bus.service();
        assert_eq!(soc.take_console(), b"bye");
        // Idle already: only the call.
        let before = soc.bus.now;
        call(&mut soc, UART_TX_WAIT_IDLE, &[0]);
        assert_eq!(soc.bus.now, before + CALL_TICKS);
    }

    #[test]
    fn cpu_frequency_is_remembered_for_the_program() {
        let mut soc = chip();
        assert_eq!(call(&mut soc, ETS_GET_CPU_FREQUENCY, &[]), 80);
        call(&mut soc, ETS_UPDATE_CPU_FREQUENCY, &[160]);
        assert_eq!(call(&mut soc, ETS_GET_CPU_FREQUENCY, &[]), 160);
    }

    #[test]
    fn conversions_to_integers_truncate_and_saturate() {
        assert_eq!(fix_df_si(-2.9), -2);
        assert_eq!(fix_df_si(3e10), i32::MAX);
        assert_eq!(fix_df_si(-3e10), i32::MIN);
        assert_eq!(fix_df_si(f64::NAN), i32::MAX);
        assert_eq!(fix_df_si(-f64::NAN), i32::MIN);
        assert_eq!(fixuns_df_si(2.9), 2);
        assert_eq!(fixuns_df_si(-2.9), 0);
        assert_eq!(fixuns_df_si(5e9), u32::MAX);
        assert_eq!(fixuns_df_si(f64::NAN), u32::MAX);
        assert_eq!(fix_df_di(-3e10), -30_000_000_000);
        assert_eq!(fix_df_di(-f64::NAN), i64::MIN);
        assert_eq!(fixuns_df_di(1e19), 10_000_000_000_000_000_000);
        assert_eq!(fixuns_df_di(-1.0), 0);
    }

    /// Two 64-bit arguments as four registers, low words first.
    fn args64(a: u64, b: u64) -> [u32; 4] {
        [a as u32, (a >> 32) as u32, b as u32, (b >> 32) as u32]
    }

    fn result64(soc: &Esp32c3) -> u64 {
        (soc.hart.x(A0 + 1) as u64) << 32 | soc.hart.x(A0) as u64
    }

    #[test]
    fn the_rest_of_the_integer_helpers() {
        let mut soc = chip();
        let neg = |v: i32| v as u32;
        assert_eq!(call(&mut soc, CTZSI2, &[0x0001_0000]), 16);
        call(&mut soc, CTZDI2, &args64(1 << 40, 0));
        assert_eq!(soc.hart.x(A0), 40);
        call(&mut soc, CLZDI2, &args64(1 << 40, 0));
        assert_eq!(soc.hart.x(A0), 23);
        assert_eq!(call(&mut soc, CLRSBSI2, &[neg(-1)]), 31);
        assert_eq!(call(&mut soc, CLRSBSI2, &[1]), 30);
        assert_eq!(call(&mut soc, POPCOUNTSI2, &[0xF0F0]), 8);
        assert_eq!(call(&mut soc, PARITYSI2, &[0b111]), 1);
        assert_eq!(call(&mut soc, BSWAPSI2, &[0x1234_5678]), 0x7856_3412);
        assert_eq!(call(&mut soc, DIVSI3, &[neg(-7), 2]), neg(-3));
        assert_eq!(call(&mut soc, MODSI3, &[neg(-7), 2]), neg(-1));
        assert_eq!(call(&mut soc, DIVSI3, &[5, 0]), u32::MAX);
        assert_eq!(call(&mut soc, MODSI3, &[5, 0]), 5);
        assert_eq!(
            call(&mut soc, DIVSI3, &[neg(i32::MIN), neg(-1)]),
            neg(i32::MIN)
        );
        assert_eq!(call(&mut soc, UDIVSI3, &[7, 2]), 3);
        assert_eq!(call(&mut soc, UMODSI3, &[7, 2]), 1);
        assert_eq!(call(&mut soc, MULSI3, &[0x1_0001, 0x1_0001]), 0x2_0001);
        call(&mut soc, DIVDI3, &args64(-7i64 as u64, 2));
        assert_eq!(result64(&soc) as i64, -3);
        call(&mut soc, MODDI3, &args64(-7i64 as u64, 2));
        assert_eq!(result64(&soc) as i64, -1);
        call(&mut soc, MULDI3, &args64(1 << 32 | 3, 5));
        assert_eq!(result64(&soc), 5 << 32 | 15);
        let a = args64(-256i64 as u64, 0);
        call(&mut soc, ASHRDI3, &[a[0], a[1], 4]);
        assert_eq!(result64(&soc) as i64, -16);
        call(&mut soc, NEGDI2, &args64(5, 0));
        assert_eq!(result64(&soc) as i64, -5);
        assert_eq!(call(&mut soc, CMPDI2, &args64(-1i64 as u64, 1)), 0);
        assert_eq!(call(&mut soc, CMPDI2, &args64(1, 1)), 1);
        assert_eq!(call(&mut soc, UCMPDI2, &args64(u64::MAX, 1)), 2);
        let rem = BUF + 0x40;
        let [a0, a1, b0, b1] = args64(123_456_789_012, 1_000_000);
        call(&mut soc, UDIVMODDI4, &[a0, a1, b0, b1, rem]);
        assert_eq!(result64(&soc), 123_456);
        assert_eq!(soc.bus.read(rem, Width::Word), Ok(789_012));
        assert_eq!(soc.bus.read(rem + 4, Width::Word), Ok(0));
        put_str(&mut soc, BUF, b"abcd");
        put_str(&mut soc, BUF + 8, b"abzd");
        assert_eq!(call(&mut soc, GCC_BCMP, &[BUF, BUF + 8, 2]), 0);
        assert_eq!(
            call(&mut soc, GCC_BCMP, &[BUF, BUF + 8, 4]),
            neg(-(b'z' as i32 - b'c' as i32))
        );
    }

    #[test]
    fn the_rest_of_the_floating_point_helpers() {
        let mut soc = chip();
        let f = |v: f32| v.to_bits();
        let d = |v: f64| [v.to_bits() as u32, (v.to_bits() >> 32) as u32];
        let getd = |soc: &Esp32c3| f64::from_bits(result64(soc));
        assert_eq!(call(&mut soc, ADDSF3, &[f(1.5), f(0.25)]), f(1.75));
        assert_eq!(call(&mut soc, SUBSF3, &[f(1.5), f(0.25)]), f(1.25));
        assert_eq!(call(&mut soc, DIVSF3, &[f(1.5), f(0.25)]), f(6.0));
        assert_eq!(call(&mut soc, NEGSF2, &[f(0.0)]), f(-0.0));
        let x = d(2.5);
        call(&mut soc, NEGDF2, &x);
        assert_eq!(getd(&soc), -2.5);
        assert_eq!(call(&mut soc, TRUNCDFSF2, &d(0.1)), f(0.1));
        assert_eq!(call(&mut soc, FLOATSISF, &[(-3i32) as u32]), f(-3.0));
        call(&mut soc, FLOATDIDF, &args64(-5i64 as u64, 0)[..2]);
        assert_eq!(getd(&soc), -5.0);
        // 2^53 + 1 does not fit a double: ties to even.
        call(&mut soc, FLOATUNDIDF, &args64((1 << 53) + 1, 0)[..2]);
        assert_eq!(getd(&soc), 9_007_199_254_740_992.0);
        assert_eq!(
            call(&mut soc, FLOATUNDISF, &args64(u64::MAX, 0)[..2]),
            f(18_446_744_073_709_551_615.0)
        );
        assert_eq!(call(&mut soc, FIXSFSI, &[f(-2.5)]), (-2i32) as u32);
        call(&mut soc, FIXDFDI, &d(-1e12));
        assert_eq!(result64(&soc) as i64, -1_000_000_000_000);
        assert_eq!(call(&mut soc, FIXUNSDFSI, &d(3.9)), 3);
        for (a, b) in [(1.0f32, 2.0f32), (2.0, 1.0), (1.0, 1.0), (f32::NAN, 1.0)] {
            let ge = call(&mut soc, GESF2, &[f(a), f(b)]) as i32 >= 0;
            assert_eq!(ge, a >= b, "{a} >= {b}");
            let lt = (call(&mut soc, LTSF2, &[f(a), f(b)]) as i32) < 0;
            assert_eq!(lt, a < b, "{a} < {b}");
            let ne = call(&mut soc, NESF2, &[f(a), f(b)]) != 0;
            assert_eq!(ne, a != b, "{a} != {b}");
            let unord = call(&mut soc, UNORDSF2, &[f(a), f(b)]) != 0;
            assert_eq!(unord, a.is_nan() || b.is_nan());
            let [a0, a1] = d(a as f64);
            let [b0, b1] = d(b as f64);
            let ge = call(&mut soc, GEDF2, &[a0, a1, b0, b1]) as i32 >= 0;
            assert_eq!(ge, a >= b, "{a} >= {b} as doubles");
        }
        let [x0, x1] = d(1.1);
        call(&mut soc, POWIDF2, &[x0, x1, 5]);
        assert_eq!(getd(&soc), 1.1 * 1.1 * (1.1 * 1.1) * 1.1);
        call(&mut soc, POWIDF2, &[d(2.0)[0], d(2.0)[1], (-2i32) as u32]);
        assert_eq!(getd(&soc), 0.25);
        assert_eq!(call(&mut soc, POWISF2, &[f(3.0), 3]), f(27.0));
    }
}

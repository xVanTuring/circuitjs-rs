// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's system control blocks: RESETS, CLOCKS, XOSC, ROSC, the two
//! PLLs, WATCHDOG, VREG_AND_CHIP_RESET, PSM, SYSINFO, SYSCFG, TBMAN,
//! BUSCTRL, and the QSPI pin banks (IO_QSPI, PADS_QSPI) and XIP control.
//!
//! Sources: RP2040 datasheet §2.13–2.18 and §4.7; register layouts and reset
//! values from pico-sdk's `hardware/regs/{resets,clocks,xosc,rosc,pll,
//! watchdog,vreg_and_chip_reset,psm,sysinfo,syscfg,tbman,busctrl,xip}.h`.
//!
//! What matters to firmware here is that every "ready" bit it polls comes up
//! (`RESET_DONE`, XOSC `STABLE`, PLL `LOCK`, the glitchless muxes'
//! `SELECTED`), and that `clk_sys` — which the model's time runs on — is
//! worked out from the registers the way the hardware would: source mux,
//! auxiliary mux, PLL feedback and post dividers, clock divider.
//!
//! Model choices:
//!
//! * Oscillators start and PLLs lock at once. The crystal is 12 MHz (the
//!   Pico's); the ring oscillator runs at its nominal 6.5 MHz.
//! * The watchdog counts down against the model's microseconds, two counts a
//!   tick as the chip does (erratum RP2040-E1), and a timeout or a TRIGGER
//!   write asks for a chip reset. The tick generator is not modelled: TIMER
//!   and the watchdog see true microseconds whatever `TICK.CYCLES` says.
//! * The frequency counter (`FC0`) reports the selected clock at once.
//! * Everything else is plain storage with its reset value.

/// Block base addresses (datasheet §2.2, `addressmap.h`).
pub const SYSINFO_BASE: u32 = 0x4000_0000;
pub const SYSCFG_BASE: u32 = 0x4000_4000;
pub const CLOCKS_BASE: u32 = 0x4000_8000;
pub const RESETS_BASE: u32 = 0x4000_C000;
pub const PSM_BASE: u32 = 0x4001_0000;
pub const IO_QSPI_BASE: u32 = 0x4001_8000;
pub const PADS_QSPI_BASE: u32 = 0x4002_0000;
pub const XOSC_BASE: u32 = 0x4002_4000;
pub const PLL_SYS_BASE: u32 = 0x4002_8000;
pub const PLL_USB_BASE: u32 = 0x4002_C000;
pub const BUSCTRL_BASE: u32 = 0x4003_0000;
pub const WATCHDOG_BASE: u32 = 0x4005_8000;
pub const ROSC_BASE: u32 = 0x4006_0000;
pub const VREG_BASE: u32 = 0x4006_4000;
pub const TBMAN_BASE: u32 = 0x4006_C000;
pub const XIP_CTRL_BASE: u32 = 0x1400_0000;

/// RESETS bits (`resets.h`).
pub const RESET_ADC: u32 = 1 << 0;
pub const RESET_I2C0: u32 = 1 << 3;
pub const RESET_I2C1: u32 = 1 << 4;
pub const RESET_IO_BANK0: u32 = 1 << 5;
pub const RESET_IO_QSPI: u32 = 1 << 6;
pub const RESET_PADS_BANK0: u32 = 1 << 8;
pub const RESET_PADS_QSPI: u32 = 1 << 9;
pub const RESET_PIO0: u32 = 1 << 10;
pub const RESET_PIO1: u32 = 1 << 11;
pub const RESET_PWM: u32 = 1 << 14;
pub const RESET_SPI0: u32 = 1 << 16;
pub const RESET_SPI1: u32 = 1 << 17;
pub const RESET_TIMER: u32 = 1 << 21;
pub const RESET_UART0: u32 = 1 << 22;
pub const RESET_UART1: u32 = 1 << 23;
pub const RESET_USBCTRL: u32 = 1 << 24;
const RESET_ALL: u32 = 0x01FF_FFFF;

pub const XOSC_HZ: u64 = 12_000_000;
pub const ROSC_HZ: u64 = 6_500_000;

/// XOSC/ROSC `CTRL.ENABLE` magic values.
const ENABLE_MAGIC: u32 = 0xFAB;
const DISABLE_MAGIC: u32 = 0xD1E;
const STATUS_STABLE: u32 = 1 << 31;
const STATUS_ENABLED: u32 = 1 << 12;

/// `SYSINFO_CHIP_ID`: RP2040 B2 (revision 2, part 2, manufacturer 0x927).
pub const CHIP_ID: u32 = 0x2000_2927;

/// Scratch registers 4..7 carry the bootrom's watchdog-boot request
/// (`watchdog_reboot`): magic, entry XOR magic, entry, stack pointer.
pub const WATCHDOG_BOOT_MAGIC: u32 = 0xB007_C0D3;

/// What a register write set in motion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effect {
    /// A clock source or divider changed: `clk_sys` may have a new rate.
    pub clocks: bool,
    /// RESETS changed: these blocks went into reset…
    pub reset_asserted: u32,
    /// …and these came out of it.
    pub reset_released: u32,
    /// The watchdog was triggered by software.
    pub watchdog_trigger: bool,
}

#[derive(Clone, Copy, Debug)]
struct Pll {
    cs: u32,
    pwr: u32,
    fbdiv: u32,
    prim: u32,
}

impl Default for Pll {
    fn default() -> Self {
        Pll {
            cs: 1,
            pwr: 0x2D,
            fbdiv: 0,
            prim: 0x0007_7000,
        }
    }
}

impl Pll {
    fn powered(&self) -> bool {
        // PD (bit 0) and VCOPD (bit 5) both clear.
        self.pwr & (1 | 1 << 5) == 0 && (16..=320).contains(&self.fbdiv)
    }

    /// The PLL's output (datasheet §2.18.2): (FREF / REFDIV) × FBDIV /
    /// (POSTDIV1 × POSTDIV2), or FREF / REFDIV in bypass.
    fn out_hz(&self, fref: u64) -> u64 {
        let refdiv = u64::from(self.cs & 0x3F).max(1);
        if self.cs & 1 << 8 != 0 {
            return fref / refdiv;
        }
        if !self.powered() || self.pwr & 1 << 3 != 0 {
            return 0;
        }
        let vco = fref / refdiv * u64::from(self.fbdiv);
        let pd1 = u64::from(self.prim >> 16 & 7).max(1);
        let pd2 = u64::from(self.prim >> 12 & 7).max(1);
        vco / (pd1 * pd2)
    }

    fn read(&self, off: u32) -> Option<u32> {
        Some(match off {
            0x0 => self.cs & !(1 << 31) | (self.powered() as u32) << 31,
            0x4 => self.pwr,
            0x8 => self.fbdiv,
            0xC => self.prim,
            _ => return None,
        })
    }

    fn write(&mut self, off: u32, v: u32) -> bool {
        match off {
            0x0 => self.cs = v & (1 << 8 | 0x3F),
            0x4 => self.pwr = v & 0x2D,
            0x8 => self.fbdiv = v & 0xFFF,
            0xC => self.prim = v & 0x0007_7000,
            _ => return false,
        }
        true
    }
}

/// The watchdog (datasheet §4.7).
#[derive(Clone, Debug)]
struct Watchdog {
    ctrl: u32,
    /// Counts left at `since_us`; the counter runs while CTRL.ENABLE is set.
    count: u32,
    since_us: u64,
    reason: u32,
    scratch: [u32; 8],
    tick: u32,
}

impl Default for Watchdog {
    fn default() -> Self {
        Watchdog {
            ctrl: 0x0700_0000,
            count: 0,
            since_us: 0,
            reason: 0,
            scratch: [0; 8],
            tick: 0x200,
        }
    }
}

impl Watchdog {
    fn enabled(&self) -> bool {
        self.ctrl & 1 << 30 != 0
    }

    /// Counts left at `now_us`: two a microsecond (RP2040-E1).
    fn remaining(&self, now_us: u64) -> u32 {
        if !self.enabled() {
            return self.count;
        }
        let spent = now_us.saturating_sub(self.since_us).saturating_mul(2);
        u64::from(self.count).saturating_sub(spent) as u32
    }

    /// The microsecond the counter reaches zero, when it is running.
    fn deadline_us(&self) -> Option<u64> {
        self.enabled()
            .then(|| self.since_us + u64::from(self.count).div_ceil(2))
    }
}

/// All the system control blocks.
#[derive(Clone, Debug)]
pub struct System {
    pub reset: u32,
    wdsel: u32,
    clocks: [u32; 0x32],
    xosc_ctrl: u32,
    xosc_startup: u32,
    xosc_dormant: u32,
    /// The XOSC down counter held this value at `xosc_count_ns`.
    xosc_count: u32,
    xosc_count_ns: u64,
    rosc: [u32; 9],
    rosc_rng: u32,
    pll: [Pll; 2],
    watchdog: Watchdog,
    vreg: [u32; 3],
    psm: [u32; 3],
    syscfg: [u32; 7],
    busctrl: [u32; 10],
    io_qspi: [u32; 0x16],
    pads_qspi: [u32; 7],
    xip_ctrl: [u32; 8],
}

impl Default for System {
    fn default() -> Self {
        let mut clocks = [0u32; 0x32];
        // Every DIV register resets to 1.0 (0x100); SELECTED reads are
        // computed; RESUS_CTRL resets to 0xFF.
        for off in [0x04, 0x10, 0x1C, 0x28, 0x34, 0x40, 0x58, 0x64, 0x70] {
            clocks[off / 4] = 0x100;
        }
        clocks[0x78 / 4] = 0xFF;
        System {
            reset: RESET_ALL,
            wdsel: 0,
            clocks,
            xosc_ctrl: 0,
            xosc_startup: 0,
            xosc_dormant: 0,
            xosc_count: 0,
            xosc_count_ns: 0,
            rosc: [0xAA0 | 0xFAB << 12, 0, 0, 0, 0, 0, 0x8, 0, 0],
            rosc_rng: 0x1234_5678,
            pll: [Pll::default(); 2],
            watchdog: Watchdog::default(),
            // VREG: 1.10 V enabled; CHIP_RESET: HAD_POR.
            vreg: [0xB1, 0x91, 1 << 8],
            psm: [0; 3],
            syscfg: [0, 0, 0, 0, 0, 0x66, 0],
            busctrl: [0, 1, 0, 0x1F, 0, 0x1F, 0, 0x1F, 0, 0x1F],
            io_qspi: [0; 0x16],
            pads_qspi: [0, 0x56, 0x52, 0x52, 0x52, 0x52, 0x5A],
            xip_ctrl: [3, 0, 2, 0, 0, 0, 0, 0],
        }
    }
}

impl System {
    /// A chip after its bootrom: QSPI pins out of reset so XIP works.
    pub fn after_bootrom() -> Self {
        System {
            reset: RESET_ALL & !(RESET_IO_QSPI | RESET_PADS_QSPI),
            ..Default::default()
        }
    }

    fn xosc_enabled(&self) -> bool {
        self.xosc_ctrl >> 12 & 0xFFF == ENABLE_MAGIC
    }

    fn xosc_hz(&self) -> u64 {
        if self.xosc_enabled() {
            XOSC_HZ
        } else {
            0
        }
    }

    pub fn pll_sys_hz(&self) -> u64 {
        self.pll[0].out_hz(self.xosc_hz())
    }

    pub fn pll_usb_hz(&self) -> u64 {
        self.pll[1].out_hz(self.xosc_hz())
    }

    fn clk(&self, off: usize) -> u32 {
        self.clocks[off / 4]
    }

    /// `src_hz` through a divider register with an integer part from bit 8
    /// up and an 8-bit fraction (a zero integer part is the largest one).
    fn divide(src_hz: u64, div: u32, int_bits: u32) -> u64 {
        let int = u64::from(div >> 8) & ((1 << int_bits) - 1);
        let int = if int == 0 { 1 << int_bits } else { int };
        let fixed = (int << 8) | u64::from(div & 0xFF);
        src_hz * 256 / fixed
    }

    pub fn clk_ref_hz(&self) -> u64 {
        let ctrl = self.clk(0x30);
        let src = match ctrl & 3 {
            0 => ROSC_HZ,
            1 => match ctrl >> 5 & 3 {
                0 => self.pll_usb_hz(),
                _ => 0,
            },
            _ => self.xosc_hz(),
        };
        // CLK_REF_DIV has a two-bit integer part and no fraction.
        Self::divide(src, self.clk(0x34) & 0x300, 2)
    }

    pub fn clk_sys_hz(&self) -> u64 {
        let ctrl = self.clk(0x3C);
        let src = if ctrl & 1 == 0 {
            self.clk_ref_hz()
        } else {
            match ctrl >> 5 & 7 {
                0 => self.pll_sys_hz(),
                1 => self.pll_usb_hz(),
                2 => ROSC_HZ,
                3 => self.xosc_hz(),
                _ => 0,
            }
        };
        Self::divide(src, self.clk(0x40), 24)
    }

    /// The source of `clk_usb`, `clk_adc` and `clk_rtc`'s auxiliary muxes.
    fn aux_usb_hz(&self, ctrl: u32) -> u64 {
        match ctrl >> 5 & 7 {
            0 => self.pll_usb_hz(),
            1 => self.pll_sys_hz(),
            2 => ROSC_HZ,
            3 => self.xosc_hz(),
            _ => 0,
        }
    }

    pub fn clk_peri_hz(&self) -> u64 {
        let ctrl = self.clk(0x48);
        if ctrl & 1 << 11 == 0 {
            return 0;
        }
        match ctrl >> 5 & 7 {
            0 => self.clk_sys_hz(),
            1 => self.pll_sys_hz(),
            2 => self.pll_usb_hz(),
            3 => ROSC_HZ,
            4 => self.xosc_hz(),
            _ => 0,
        }
    }

    pub fn clk_adc_hz(&self) -> u64 {
        let ctrl = self.clk(0x60);
        if ctrl & 1 << 11 == 0 {
            return 0;
        }
        Self::divide(self.aux_usb_hz(ctrl), self.clk(0x64) & 0x300, 2)
    }

    pub fn clk_usb_hz(&self) -> u64 {
        let ctrl = self.clk(0x54);
        if ctrl & 1 << 11 == 0 {
            return 0;
        }
        Self::divide(self.aux_usb_hz(ctrl), self.clk(0x58) & 0x300, 2)
    }

    fn fc0_hz(&self) -> u64 {
        match self.clk(0x94) {
            1 => self.pll_sys_hz(),
            2 => self.pll_usb_hz(),
            3 | 4 => ROSC_HZ,
            5 => self.xosc_hz(),
            9 => self.clk_ref_hz(),
            0xA => self.clk_sys_hz(),
            0xB => self.clk_peri_hz(),
            0xC => self.clk_usb_hz(),
            0xD => self.clk_adc_hz(),
            _ => 0,
        }
    }

    fn clocks_read(&self, off: u32) -> Option<u32> {
        let o = off as usize;
        Some(match o {
            // Glitchless muxes report the selected source one-hot.
            0x38 => 1 << (self.clk(0x30) & 3),
            0x44 => 1 << (self.clk(0x3C) & 1),
            0x08 | 0x14 | 0x20 | 0x2C | 0x50 | 0x5C | 0x68 | 0x74 => 1,
            // FC0_STATUS: DONE and RUNNING clear.
            0x98 => 1 << 4,
            0x9C => {
                let hz = self.fc0_hz();
                let khz = (hz / 1000) as u32;
                let frac = ((hz % 1000) * 32 / 1000) as u32;
                khz << 5 | frac
            }
            0xB0 | 0xB4 => u32::MAX,
            _ if o < 0xC8 => self.clk(o),
            _ => return None,
        })
    }

    /// A register read in one of these blocks at `base + off`.
    pub fn read(&mut self, base: u32, off: u32, now_ns: u64) -> Option<u32> {
        let now_us = now_ns / 1000;
        let idx = (off / 4) as usize;
        Some(match base {
            SYSINFO_BASE => match off {
                0x00 => CHIP_ID,
                // PLATFORM: ASIC.
                0x04 => 2,
                0x40 => 0,
                _ => return None,
            },
            SYSCFG_BASE => *self.syscfg.get(idx)?,
            CLOCKS_BASE => return self.clocks_read(off),
            RESETS_BASE => match off {
                0x0 => self.reset,
                0x4 => self.wdsel,
                // Blocks come out of reset at once.
                0x8 => !self.reset & RESET_ALL,
                _ => return None,
            },
            PSM_BASE => match off {
                0x0..=0x8 => self.psm[idx],
                // DONE: every domain is powered.
                0xC => 0x1_FFFF,
                _ => return None,
            },
            IO_QSPI_BASE => *self.io_qspi.get(idx)?,
            PADS_QSPI_BASE => *self.pads_qspi.get(idx)?,
            XOSC_BASE => match off {
                0x00 => self.xosc_ctrl,
                0x04 => {
                    if self.xosc_enabled() {
                        STATUS_STABLE | STATUS_ENABLED
                    } else {
                        0
                    }
                }
                0x08 => self.xosc_dormant,
                0x0C => self.xosc_startup,
                0x1C => {
                    let spent = now_ns.saturating_sub(self.xosc_count_ns) * XOSC_HZ / 1_000_000_000;
                    u64::from(self.xosc_count).saturating_sub(spent) as u32
                }
                _ => return None,
            },
            PLL_SYS_BASE => return self.pll[0].read(off),
            PLL_USB_BASE => return self.pll[1].read(off),
            BUSCTRL_BASE => *self.busctrl.get(idx)?,
            WATCHDOG_BASE => match off {
                0x00 => self.watchdog.ctrl & !0x00FF_FFFF | self.watchdog.remaining(now_us),
                0x04 => 0,
                0x08 => self.watchdog.reason,
                0x0C..=0x28 => self.watchdog.scratch[idx - 3],
                // TICK: RUNNING follows ENABLE.
                0x2C => self.watchdog.tick | (self.watchdog.tick >> 9 & 1) << 10,
                _ => return None,
            },
            ROSC_BASE => match off {
                0x18 => STATUS_STABLE | STATUS_ENABLED | 1 << 16,
                0x1C => {
                    // RANDOMBIT: xorshift32 (Marsaglia 2003), not ring noise,
                    // so a run replays exactly.
                    let mut x = self.rosc_rng;
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    self.rosc_rng = x;
                    x & 1
                }
                _ => *self.rosc.get(idx)?,
            },
            VREG_BASE => match off {
                // VREG.ROK: the regulator output is in regulation.
                0x0 => self.vreg[0] | 1 << 12,
                0x4 | 0x8 => self.vreg[idx],
                _ => return None,
            },
            TBMAN_BASE => match off {
                0x0 => 5,
                _ => return None,
            },
            XIP_CTRL_BASE => match off {
                // STAT: FIFO empty, flush done.
                0x08 => 3,
                _ => *self.xip_ctrl.get(idx)?,
            },
            _ => return None,
        })
    }

    /// A register write; `None` when nothing here owns the register.
    pub fn write(&mut self, base: u32, off: u32, v: u32, now_ns: u64) -> Option<Effect> {
        let now_us = now_ns / 1000;
        let idx = (off / 4) as usize;
        let mut fx = Effect::default();
        match base {
            SYSINFO_BASE | TBMAN_BASE => {}
            SYSCFG_BASE => *self.syscfg.get_mut(idx)? = v,
            CLOCKS_BASE => {
                if off >= 0xC8 {
                    return None;
                }
                self.clocks[idx] = v;
                fx.clocks = true;
            }
            RESETS_BASE => match off {
                0x0 => {
                    let new = v & RESET_ALL;
                    fx.reset_asserted = new & !self.reset;
                    fx.reset_released = self.reset & !new;
                    self.reset = new;
                }
                0x4 => self.wdsel = v & RESET_ALL,
                _ => {}
            },
            PSM_BASE => {
                if off <= 0x8 {
                    self.psm[idx] = v & 0x1_FFFF;
                }
            }
            IO_QSPI_BASE => *self.io_qspi.get_mut(idx)? = v,
            PADS_QSPI_BASE => *self.pads_qspi.get_mut(idx)? = v,
            XOSC_BASE => {
                match off {
                    0x00 => {
                        // Writes of anything but the two magics leave the
                        // enable as it was (and would set BADWRITE).
                        let en = v >> 12 & 0xFFF;
                        let keep = if en == ENABLE_MAGIC || en == DISABLE_MAGIC {
                            en
                        } else {
                            self.xosc_ctrl >> 12 & 0xFFF
                        };
                        self.xosc_ctrl = keep << 12 | (v & 0xFFF);
                    }
                    0x08 => self.xosc_dormant = v,
                    0x0C => self.xosc_startup = v & 0x10_3FFF,
                    0x1C => {
                        self.xosc_count = v & 0xFF;
                        self.xosc_count_ns = now_ns;
                    }
                    _ => {}
                }
                fx.clocks = true;
            }
            PLL_SYS_BASE => {
                self.pll[0].write(off, v);
                fx.clocks = true;
            }
            PLL_USB_BASE => {
                self.pll[1].write(off, v);
                fx.clocks = true;
            }
            BUSCTRL_BASE => {
                if idx < self.busctrl.len() && off != 0x4 {
                    self.busctrl[idx] = v;
                }
            }
            WATCHDOG_BASE => match off {
                0x00 => {
                    let wd = &mut self.watchdog;
                    wd.count = wd.remaining(now_us);
                    wd.since_us = now_us;
                    wd.ctrl = v & 0x4700_0000;
                    if v & 1 << 31 != 0 {
                        fx.watchdog_trigger = true;
                    }
                }
                0x04 => {
                    self.watchdog.count = v & 0x00FF_FFFF;
                    self.watchdog.since_us = now_us;
                }
                0x0C..=0x28 => self.watchdog.scratch[idx - 3] = v,
                0x2C => self.watchdog.tick = v & 0x3FF,
                _ => {}
            },
            ROSC_BASE => {
                if idx < self.rosc.len() && off != 0x18 && off != 0x1C {
                    self.rosc[idx] = v;
                }
            }
            VREG_BASE => match off {
                0x0 => self.vreg[0] = v & 0xF3,
                0x4 => self.vreg[1] = v & 0xF1,
                // CHIP_RESET: only PSM_RESTART_FLAG is writable.
                0x8 => self.vreg[2] = self.vreg[2] & !(1 << 24) | v & 1 << 24,
                _ => {}
            },
            XIP_CTRL_BASE => {
                if off != 0x08 {
                    *self.xip_ctrl.get_mut(idx)? = v;
                }
            }
            _ => return None,
        }
        Some(fx)
    }

    /// The microsecond the watchdog next fires, when it is running.
    pub fn watchdog_deadline_us(&self) -> Option<u64> {
        self.watchdog.deadline_us()
    }

    /// The state the watchdog and the chip-reset flags carry through a
    /// watchdog reset (datasheet §4.7.3: scratch registers survive, REASON
    /// says why), onto the fresh blocks of the chip after the reset.
    pub fn carry_over_watchdog(&mut self, old: &System, timer_fired: bool) {
        self.watchdog.scratch = old.watchdog.scratch;
        self.watchdog.reason = if timer_fired { 1 } else { 2 };
        self.vreg[2] = old.vreg[2] & !(1 << 8);
    }

    /// Watchdog scratch register `n`.
    pub fn scratch(&self, n: usize) -> u32 {
        self.watchdog.scratch[n]
    }

    /// Stop the watchdog (done by the bootrom on every boot).
    pub fn stop_watchdog(&mut self) {
        self.watchdog.ctrl &= !(1 << 30);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_reset_the_chip_runs_on_the_ring_oscillator() {
        let s = System::default();
        assert_eq!(s.clk_sys_hz(), ROSC_HZ);
        assert_eq!(s.clk_ref_hz(), ROSC_HZ);
        assert_eq!(s.clk_peri_hz(), 0, "clk_peri is not enabled");
    }

    #[test]
    fn resets_report_done_for_released_blocks() {
        let mut s = System::after_bootrom();
        let done = s.read(RESETS_BASE, 8, 0).unwrap();
        assert_eq!(done, RESET_IO_QSPI | RESET_PADS_QSPI);
        let fx = s.write(RESETS_BASE, 0, s.reset & !RESET_TIMER, 0).unwrap();
        assert_eq!(fx.reset_released, RESET_TIMER);
        assert_eq!(fx.reset_asserted, 0);
        let fx = s.write(RESETS_BASE, 0, s.reset | RESET_IO_QSPI, 0).unwrap();
        assert_eq!(fx.reset_asserted, RESET_IO_QSPI);
        assert_ne!(s.read(RESETS_BASE, 8, 0).unwrap() & RESET_TIMER, 0);
    }

    /// The SDK's clock bring-up for 125 MHz, then arduino-pico's 200 MHz.
    #[test]
    fn clk_sys_follows_the_pll_and_muxes() {
        let mut s = System::after_bootrom();
        // xosc_init: CTRL = 1_15MHZ, then set ENABLE to 0xFAB.
        s.write(XOSC_BASE, 0, 0xAA0, 0);
        assert_eq!(s.read(XOSC_BASE, 4, 0).unwrap() & STATUS_STABLE, 0);
        s.write(XOSC_BASE, 0, 0xFAB << 12 | 0xAA0, 0);
        assert_ne!(s.read(XOSC_BASE, 4, 0).unwrap() & STATUS_STABLE, 0);
        // pll_init(pll_sys, 1, 1500 MHz, 6, 2): FBDIV 125, power on.
        s.write(PLL_SYS_BASE, 0x0, 1, 0);
        s.write(PLL_SYS_BASE, 0x8, 125, 0);
        s.write(PLL_SYS_BASE, 0x4, 0x2D & !(1 | 1 << 5), 0);
        assert_ne!(s.read(PLL_SYS_BASE, 0, 0).unwrap() & 1 << 31, 0, "locked");
        s.write(PLL_SYS_BASE, 0xC, 6 << 16 | 2 << 12, 0);
        s.write(PLL_SYS_BASE, 0x4, 0, 0);
        assert_eq!(s.pll_sys_hz(), 125_000_000);
        // clk_ref from XOSC; clk_sys from its aux mux (PLL_SYS).
        s.write(CLOCKS_BASE, 0x30, 2, 0);
        assert_eq!(s.read(CLOCKS_BASE, 0x38, 0), Some(1 << 2));
        assert_eq!(s.clk_ref_hz(), 12_000_000);
        s.write(CLOCKS_BASE, 0x3C, 1, 0);
        assert_eq!(s.read(CLOCKS_BASE, 0x44, 0), Some(2));
        assert_eq!(s.clk_sys_hz(), 125_000_000);
        // clk_peri = clk_sys, enabled.
        s.write(CLOCKS_BASE, 0x48, 1 << 11, 0);
        assert_eq!(s.clk_peri_hz(), 125_000_000);
        // 200 MHz: VCO 1200 MHz (FBDIV 100), post dividers 6 and 1.
        s.write(PLL_SYS_BASE, 0x8, 100, 0);
        s.write(PLL_SYS_BASE, 0xC, 6 << 16 | 1 << 12, 0);
        assert_eq!(s.clk_sys_hz(), 200_000_000);
        // A fractional divider of 2.5.
        s.write(CLOCKS_BASE, 0x40, 2 << 8 | 128, 0);
        assert_eq!(s.clk_sys_hz(), 80_000_000);
        // The frequency counter reports clk_sys in kHz << 5.
        s.write(CLOCKS_BASE, 0x94, 0xA, 0);
        assert_eq!(s.read(CLOCKS_BASE, 0x9C, 0), Some(80_000 << 5));
    }

    #[test]
    fn the_watchdog_counts_two_per_microsecond() {
        let mut s = System::default();
        // watchdog_enable(1 ms): LOAD = 2000, CTRL.ENABLE.
        s.write(WATCHDOG_BASE, 4, 2000, 0);
        s.write(WATCHDOG_BASE, 0, 1 << 30, 0);
        assert_eq!(s.watchdog_deadline_us(), Some(1000));
        assert_eq!(s.read(WATCHDOG_BASE, 0, 400_000).unwrap() & 0xFF_FFFF, 1200);
        // watchdog_update at 500 µs pushes the deadline out.
        s.write(WATCHDOG_BASE, 4, 2000, 500_000);
        assert_eq!(s.watchdog_deadline_us(), Some(1500));
        let fx = s.write(WATCHDOG_BASE, 0, 1 << 31, 600_000).unwrap();
        assert!(fx.watchdog_trigger);
    }
}

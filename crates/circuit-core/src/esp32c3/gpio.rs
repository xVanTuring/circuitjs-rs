// SPDX-License-Identifier: GPL-2.0-or-later
//! GPIO, the GPIO matrix, and the IO MUX: what each of the 22 pads does.
//!
//! Register layout is from `soc/esp32c3/register/soc/gpio_reg.h` and
//! `io_mux_reg.h`; signal numbers from `soc/esp32c3/include/soc/gpio_sig_map.h`;
//! how drivers program them from `hal/esp32c3/include/hal/gpio_ll.h`.
//!
//! A pad in the GPIO function (`MCU_SEL` = 1) takes its output from the
//! matrix: `FUNCn_OUT_SEL` names a peripheral signal, and signal 128
//! (`SIG_GPIO_OUT_IDX`) is the `GPIO_OUT` bit itself, enabled by the
//! `GPIO_ENABLE` bit, each optionally inverted. Its input is readable in
//! `GPIO_IN` while `FUN_IE` is set; `FUN_PU`/`FUN_PD` add weak pulls.
//!
//! Model choices:
//! * Peripheral output signals reach a pad through the matrix when their
//!   peripheral reports them ([`Gpio::set_signal`]): the LEDC, RMT and SPI
//!   (GPSPI2) outputs; the SPI chip selects idle high. The UART transmit
//!   signals and the I²C lines sit at their idle high level. A pad routed to
//!   any other signal does not drive.
//! * A pad reads what it drives itself; failing that, what a pad the circuit
//!   wires straight to it drives ([`Gpio::set_links`]); failing that, the
//!   outside level the host last presented. Input signals (SPI's MISO) are
//!   read the same way through `GPIO_FUNCn_IN_SEL_CFG`.
//! * A pad with `PAD_DRIVER` set is open-drain: it drives low and releases
//!   instead of driving high.
//! * A pad left in another IO MUX function (the UART0 pads out of reset)
//!   behaves as that function at rest: U0TXD drives high, the rest release.
//! * Out of reset every pad is a GPIO input (`FUN_IE`, drive strength 2)
//!   except GPIO18–21 (USB and UART0, function 0); GPIO9 (the boot strap)
//!   and the UART0 pads have their pull-ups on. `GPIO_STRAP` reports a
//!   flash boot with GPIO8 and GPIO9 high.
//! * Interrupt types (`GPIO_PINn_INT_TYPE`): 1 rising, 2 falling, 3 either
//!   edge, 4 low level, 5 high level. Edges are seen when the outside
//!   world's levels arrive; level types set their status bit whenever the
//!   level holds. The CPU interrupt follows `STATUS` masked by each pin's
//!   `INT_ENA` bit 0 (`GPIO_LL_PRO_CPU_INTR_ENA`).

pub const GPIO_BASE: u32 = 0x6000_4000;
pub const IO_MUX_BASE: u32 = 0x6000_9000;

/// Pads with an IO MUX register, GPIO0..GPIO21 (`MAX_PAD_GPIO_NUM`).
pub const PADS: usize = 22;
/// GPIO register slots (`GPIO_PIN0_REG`.. and `FUNCn_OUT_SEL_CFG`..).
const GPIO_PINS: usize = 26;

pub const OUT: u32 = 0x04;
pub const OUT_W1TS: u32 = 0x08;
pub const OUT_W1TC: u32 = 0x0C;
pub const ENABLE: u32 = 0x20;
pub const ENABLE_W1TS: u32 = 0x24;
pub const ENABLE_W1TC: u32 = 0x28;
pub const STRAP: u32 = 0x38;
pub const IN: u32 = 0x3C;
pub const STATUS: u32 = 0x44;
pub const STATUS_W1TS: u32 = 0x48;
pub const STATUS_W1TC: u32 = 0x4C;
pub const PCPU_INT: u32 = 0x5C;
pub const PCPU_NMI_INT: u32 = 0x60;
pub const CPUSDIO_INT: u32 = 0x64;
pub const PIN0: u32 = 0x74;
pub const STATUS_NEXT: u32 = 0x14C;
pub const FUNC0_IN_SEL_CFG: u32 = 0x154;
pub const FUNC0_OUT_SEL_CFG: u32 = 0x554;
pub const CLOCK_GATE: u32 = 0x62C;
pub const DATE: u32 = 0x6FC;

/// `SIG_GPIO_OUT_IDX`.
pub const SIG_GPIO_OUT: u32 = 128;
/// `U0TXD_OUT_IDX`, `U1TXD_OUT_IDX`.
const SIG_U0TXD: u32 = 6;
const SIG_U1TXD: u32 = 9;
/// `U0RXD_IN_IDX`, `U1RXD_IN_IDX`.
const SIG_U0RXD: u32 = 6;
const SIG_U1RXD: u32 = 9;
/// `LEDC_LS_SIG_OUT0_IDX`..`LEDC_LS_SIG_OUT5_IDX`.
const SIG_LEDC: std::ops::RangeInclusive<u32> = 45..=50;
/// `RMT_SIG_OUT0_IDX`, `RMT_SIG_OUT1_IDX`.
const SIG_RMT: std::ops::RangeInclusive<u32> = 51..=52;
/// `I2CEXT0_SCL_OUT_IDX`, `I2CEXT0_SDA_OUT_IDX`: the bytes travel on the
/// circuit's transaction-level bus ([`crate::i2c`]), so the lines stay at
/// their idle level, which an open-drain pad shows as its pull-up.
const SIG_I2C_SCL: u32 = 53;
const SIG_I2C_SDA: u32 = 54;
/// GPSPI2's outputs: `FSPICLK_OUT_IDX` .. `FSPICS5_OUT_IDX`.
pub const SIG_FSPICLK: u32 = 63;
pub const SIG_FSPIQ: u32 = 64;
pub const SIG_FSPICS0: u32 = 68;
const SIG_FSPICS5: u32 = 73;
const SIG_FSPI: std::ops::RangeInclusive<u32> = SIG_FSPICLK..=SIG_FSPICS5;
/// `GPIO_FUNCn_IN_SEL_CFG`: `SIG_IN_SEL` (through the matrix) and
/// `IN_INV_SEL`.
pub const IN_SEL_MATRIX: u32 = 1 << 6;
pub const IN_INV: u32 = 1 << 5;
/// `GPIO_PINn_PAD_DRIVER`: open-drain.
const PAD_DRIVER: u32 = 1 << 2;
const OUT_INV_SEL: u32 = 1 << 8;
const OEN_SEL: u32 = 1 << 9;
const OEN_INV_SEL: u32 = 1 << 10;

// IO MUX pad fields (`io_mux_reg.h`).
pub const FUN_PD: u32 = 1 << 7;
pub const FUN_PU: u32 = 1 << 8;
pub const FUN_IE: u32 = 1 << 9;
const MCU_SEL_SHIFT: u32 = 12;
pub const PIN_FUNC_GPIO: u32 = 1;
/// `IO_MUX_DATE_REG`, reset to `IO_MUX_DATE_VERSION`.
const IO_MUX_DATE: u32 = 0xFC;

/// What a pad does to the wire outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadDrive {
    Low,
    High,
    /// Not driving, with a weak pull-up.
    PullUp,
    /// Not driving, with a weak pull-down.
    PullDown,
    Released,
}

/// One change to what the pads drive, stamped with its tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PadChange {
    pub tick: u64,
    pub pad: usize,
    pub drive: PadDrive,
}

/// How many changes are kept for a host that is not collecting them; past
/// that the older half goes.
pub const MAX_PAD_CHANGES: usize = 65_536;

pub struct Gpio {
    out: u32,
    enable: u32,
    status: u32,
    pin: [u32; GPIO_PINS],
    in_sel: [u32; 128],
    out_sel: [u32; GPIO_PINS],
    bt_select: u32,
    sdio_select: u32,
    cpusdio_int: u32,
    clock_gate: u32,
    date: u32,
    // IO MUX
    pin_ctrl: u32,
    pads: [u32; PADS],
    io_mux_date: u32,
    /// The levels the outside world presents, one bit per pad.
    levels: u32,
    /// Peripheral output signal levels, by matrix signal number.
    signals: u128,
    /// What each pad drives, as last logged.
    drive: [PadDrive; PADS],
    changes: Vec<PadChange>,
    /// Groups of pads wired to each other, as masks.
    links: Vec<u32>,
    /// Changes logged since power-on, including the ones taken or dropped.
    logged: u64,
    /// Pads whose changes end a run early (bit n is GPIOn), and whether one
    /// has changed since the last look.
    watch: u32,
    hit: bool,
}

impl Default for Gpio {
    fn default() -> Self {
        let mut pads = [FUN_IE | 2 << 10 | PIN_FUNC_GPIO << MCU_SEL_SHIFT; PADS];
        for p in &mut pads[18..] {
            *p &= !(7 << MCU_SEL_SHIFT);
        }
        pads[9] |= FUN_PU;
        pads[20] |= FUN_PU;
        pads[21] |= FUN_PU;
        let mut g = Gpio {
            out: 0,
            enable: 0,
            status: 0,
            pin: [0; GPIO_PINS],
            in_sel: [0; 128],
            out_sel: [SIG_GPIO_OUT; GPIO_PINS],
            bt_select: 0,
            sdio_select: 0,
            cpusdio_int: 0,
            clock_gate: 1,
            date: 0x0200_6130,
            pin_ctrl: 0,
            pads,
            io_mux_date: 0x0200_6050,
            levels: 0,
            // The I²C lines and the SPI chip selects idle high.
            signals: 1 << SIG_I2C_SCL
                | 1 << SIG_I2C_SDA
                | ((1u128 << (SIG_FSPICS5 - SIG_FSPICS0 + 1)) - 1) << SIG_FSPICS0,
            drive: [PadDrive::Released; PADS],
            changes: Vec::new(),
            links: Vec::new(),
            logged: 0,
            watch: 0,
            hit: false,
        };
        for n in 0..PADS {
            g.drive[n] = g.compute_drive(n);
        }
        g
    }
}

impl Gpio {
    fn compute_drive(&self, n: usize) -> PadDrive {
        let pad = self.pads[n];
        let pull = if pad & FUN_PU != 0 {
            PadDrive::PullUp
        } else if pad & FUN_PD != 0 {
            PadDrive::PullDown
        } else {
            PadDrive::Released
        };
        if (pad >> MCU_SEL_SHIFT) & 7 != PIN_FUNC_GPIO {
            // U0TXD's own function on GPIO21 idles high.
            return if n == 21 { PadDrive::High } else { pull };
        }
        let cfg = self.out_sel[n];
        let signal = cfg & 0xFF;
        let level = match signal {
            SIG_GPIO_OUT => self.out >> n & 1 != 0,
            SIG_U0TXD | SIG_U1TXD => true,
            s if SIG_LEDC.contains(&s)
                || SIG_RMT.contains(&s)
                || SIG_FSPI.contains(&s)
                || s == SIG_I2C_SCL
                || s == SIG_I2C_SDA =>
            {
                self.signals >> s & 1 != 0
            }
            _ => return pull,
        };
        let level = level ^ (cfg & OUT_INV_SEL != 0);
        // For the plain GPIO signal, and whenever OEN_SEL forces it, the
        // enable is the GPIO_ENABLE bit; a peripheral's own enable is
        // always on.
        let mut enabled = if signal == SIG_GPIO_OUT || cfg & OEN_SEL != 0 {
            self.enable >> n & 1 != 0
        } else {
            true
        };
        enabled ^= cfg & OEN_INV_SEL != 0;
        let open_drain = self.pin[n] & PAD_DRIVER != 0;
        match (enabled, level) {
            (true, true) if open_drain => pull,
            (true, true) => PadDrive::High,
            (true, false) => PadDrive::Low,
            (false, _) => pull,
        }
    }

    /// The lowest pad in the GPIO function whose output is `signal`.
    pub fn pad_for_signal(&self, signal: u32) -> Option<usize> {
        (0..PADS).find(|&n| {
            self.out_sel[n] & 0xFF == signal && (self.pads[n] >> MCU_SEL_SHIFT) & 7 == PIN_FUNC_GPIO
        })
    }

    /// The pad input signal `sig` is routed from through the matrix, if any.
    fn pad_for_input(&self, sig: u32) -> Option<usize> {
        let cfg = *self.in_sel.get(sig as usize)?;
        let pad = (cfg & 0x1F) as usize;
        (cfg & IN_SEL_MATRIX != 0 && pad < PADS).then_some(pad)
    }

    /// UART `n`'s TX and RX pads: where the matrix routes U`n`TXD and
    /// U`n`RXD, or, for UART0, its IO MUX pins GPIO21 and GPIO20 while they
    /// are in their UART function (function 0, as out of reset).
    pub fn uart_pads(&self, n: usize) -> (Option<usize>, Option<usize>) {
        let (tx_sig, rx_sig) = if n == 0 {
            (SIG_U0TXD, SIG_U0RXD)
        } else {
            (SIG_U1TXD, SIG_U1RXD)
        };
        let io_mux =
            |pad: usize| (n == 0 && (self.pads[pad] >> MCU_SEL_SHIFT) & 7 == 0).then_some(pad);
        let tx = self.pad_for_signal(tx_sig).or_else(|| io_mux(21));
        let rx = self.pad_for_input(rx_sig).or_else(|| io_mux(20));
        (tx, rx)
    }

    /// A peripheral's output signal `signal` changed to `level` at `tick`.
    pub fn set_signal(&mut self, signal: u32, level: bool, tick: u64) {
        if signal >= 128 || (self.signals >> signal & 1 != 0) == level {
            return;
        }
        self.signals ^= 1 << signal;
        if self.out_sel.iter().any(|&cfg| cfg & 0xFF == signal) {
            self.note_drives(tick);
        }
    }

    /// Recompute every pad and log what changed at `tick`.
    fn note_drives(&mut self, tick: u64) {
        for n in 0..PADS {
            let d = self.compute_drive(n);
            if d != self.drive[n] {
                self.drive[n] = d;
                if self.watch >> n & 1 != 0 {
                    self.hit = true;
                }
                self.logged += 1;
                if self.changes.len() >= MAX_PAD_CHANGES {
                    self.changes.drain(..MAX_PAD_CHANGES / 2);
                }
                self.changes.push(PadChange {
                    tick,
                    pad: n,
                    drive: d,
                });
            }
        }
    }

    /// What pad `n` drives now.
    pub fn drive(&self, n: usize) -> PadDrive {
        self.drive[n]
    }

    /// Changes since the last call.
    pub fn take_changes(&mut self) -> Vec<PadChange> {
        std::mem::take(&mut self.changes)
    }

    /// A mark to pass to [`Gpio::changes_since`] later.
    pub fn change_mark(&self) -> u64 {
        self.logged
    }

    /// The changes logged after `mark` that nobody has taken yet.
    pub fn changes_since(&self, mark: u64) -> &[PadChange] {
        let newer = self.logged.saturating_sub(mark) as usize;
        let len = self.changes.len();
        &self.changes[len - newer.min(len)..]
    }

    /// Report a change to any of these pads (bit n is GPIOn) through
    /// [`Gpio::take_hit`].
    pub fn set_watch(&mut self, mask: u32) {
        self.watch = mask;
        self.hit = false;
    }

    /// Whether a watched pad has changed since the last call.
    pub fn take_hit(&mut self) -> bool {
        std::mem::take(&mut self.hit)
    }

    fn int_type(&self, n: usize) -> u32 {
        (self.pin[n] >> 7) & 7
    }

    /// Set a level-type pin's status bit while its level holds.
    fn level_status(&mut self) {
        for n in 0..PADS {
            let high = self.levels >> n & 1 != 0;
            match self.int_type(n) {
                4 if !high => self.status |= 1 << n,
                5 if high => self.status |= 1 << n,
                _ => {}
            }
        }
    }

    /// The levels the outside world presents on the pads.
    pub fn set_levels(&mut self, levels: u32) {
        let changed = self.levels ^ levels;
        for n in 0..PADS {
            if changed >> n & 1 == 0 {
                continue;
            }
            let rising = levels >> n & 1 != 0;
            match self.int_type(n) {
                1 if rising => self.status |= 1 << n,
                2 if !rising => self.status |= 1 << n,
                3 => self.status |= 1 << n,
                _ => {}
            }
        }
        self.levels = levels & ((1 << PADS) - 1);
        self.level_status();
    }

    fn cpu_int(&self) -> u32 {
        let mut enabled = 0;
        for n in 0..GPIO_PINS {
            if (self.pin[n] >> 13) & 1 != 0 {
                enabled |= 1 << n;
            }
        }
        self.status & enabled
    }

    pub fn irq(&self) -> bool {
        self.cpu_int() != 0
    }

    fn input(&self) -> u32 {
        let mut v = 0;
        for n in 0..PADS {
            if self.pads[n] & FUN_IE != 0 && self.pad_level(n) {
                v |= 1 << n;
            }
        }
        v
    }

    /// The level on pad `n`'s wire as the chip reads it now: what the pad
    /// itself drives, else what a pad wired to it drives ([`Gpio::set_links`];
    /// low wins), else what the outside world last presented.
    pub fn pad_level(&self, n: usize) -> bool {
        match self.drive[n] {
            PadDrive::High => return true,
            PadDrive::Low => return false,
            _ => {}
        }
        let group = self.links.iter().find(|&&g| g >> n & 1 != 0).copied();
        let mut high = false;
        for m in (0..PADS).filter(|&m| m != n && group.is_some_and(|g| g >> m & 1 != 0)) {
            match self.drive[m] {
                PadDrive::Low => return false,
                PadDrive::High => high = true,
                _ => {}
            }
        }
        high || self.levels >> n & 1 != 0
    }

    /// Pads the circuit wires straight to each other, one bit mask per
    /// group: each reads the others' drive within a run, where the outside
    /// levels only arrive between runs.
    pub fn set_links(&mut self, groups: Vec<u32>) {
        self.links = groups;
    }

    /// The level of input signal `sig` as the GPIO matrix delivers it
    /// (`GPIO_FUNCn_IN_SEL_CFG`): the pad it names, or one of the constant
    /// inputs (0x1E high, 0x1F low), optionally inverted. A signal left on
    /// its IO MUX pad (`SIG_IN_SEL` clear) reads low: the Arduino core
    /// always routes through the matrix.
    pub fn input_signal(&self, sig: u32) -> bool {
        let Some(&cfg) = self.in_sel.get(sig as usize) else {
            return false;
        };
        if cfg & IN_SEL_MATRIX == 0 {
            return false;
        }
        let level = match (cfg & 0x1F) as usize {
            0x1E => true,
            0x1F => false,
            pad if pad < PADS => self.pad_level(pad),
            _ => false,
        };
        level ^ (cfg & IN_INV != 0)
    }

    pub fn read_gpio(&self, off: u32) -> Option<u32> {
        Some(match off {
            0x00 => self.bt_select,
            OUT => self.out,
            OUT_W1TS | OUT_W1TC | ENABLE_W1TS | ENABLE_W1TC => 0,
            0x1C => self.sdio_select,
            ENABLE => self.enable,
            // Flash boot, GPIO8 and GPIO9 high.
            STRAP => 0x0C,
            IN => self.input(),
            STATUS => self.status,
            STATUS_W1TS | STATUS_W1TC => 0,
            PCPU_INT => self.cpu_int(),
            PCPU_NMI_INT => 0,
            CPUSDIO_INT => self.cpusdio_int,
            o if (PIN0..PIN0 + 4 * GPIO_PINS as u32).contains(&o) && o % 4 == 0 => {
                self.pin[((o - PIN0) / 4) as usize]
            }
            STATUS_NEXT => self.status,
            o if (FUNC0_IN_SEL_CFG..FUNC0_IN_SEL_CFG + 4 * 128).contains(&o) && o % 4 == 0 => {
                self.in_sel[((o - FUNC0_IN_SEL_CFG) / 4) as usize]
            }
            o if (FUNC0_OUT_SEL_CFG..FUNC0_OUT_SEL_CFG + 4 * GPIO_PINS as u32).contains(&o)
                && o % 4 == 0 =>
            {
                self.out_sel[((o - FUNC0_OUT_SEL_CFG) / 4) as usize]
            }
            CLOCK_GATE => self.clock_gate,
            DATE => self.date,
            _ => return None,
        })
    }

    pub fn write_gpio(&mut self, off: u32, v: u32, tick: u64) -> bool {
        let mask = (1u32 << GPIO_PINS) - 1;
        match off {
            0x00 => self.bt_select = v,
            OUT => self.out = v & mask,
            OUT_W1TS => self.out |= v & mask,
            OUT_W1TC => self.out &= !v,
            0x1C => self.sdio_select = v & 0xFF,
            ENABLE => self.enable = v & mask,
            ENABLE_W1TS => self.enable |= v & mask,
            ENABLE_W1TC => self.enable &= !v,
            STRAP | IN | PCPU_INT | PCPU_NMI_INT | STATUS_NEXT => {}
            STATUS => self.status = v & mask,
            STATUS_W1TS => self.status |= v & mask,
            STATUS_W1TC => {
                self.status &= !v;
                self.level_status();
            }
            CPUSDIO_INT => {}
            o if (PIN0..PIN0 + 4 * GPIO_PINS as u32).contains(&o) && o % 4 == 0 => {
                // SYNC2 1:0, PAD_DRIVER 2, SYNC1 4:3, INT_TYPE 9:7,
                // WAKEUP_ENABLE 10, CONFIG 12:11, INT_ENA 17:13.
                self.pin[((o - PIN0) / 4) as usize] = v & 0x0003_FF9F;
                self.level_status();
            }
            o if (FUNC0_IN_SEL_CFG..FUNC0_IN_SEL_CFG + 4 * 128).contains(&o) && o % 4 == 0 => {
                self.in_sel[((o - FUNC0_IN_SEL_CFG) / 4) as usize] = v & 0x7F;
            }
            o if (FUNC0_OUT_SEL_CFG..FUNC0_OUT_SEL_CFG + 4 * GPIO_PINS as u32).contains(&o)
                && o % 4 == 0 =>
            {
                self.out_sel[((o - FUNC0_OUT_SEL_CFG) / 4) as usize] = v & 0x7FF;
            }
            CLOCK_GATE => self.clock_gate = v & 1,
            DATE => self.date = v & 0x0FFF_FFFF,
            _ => return false,
        }
        self.note_drives(tick);
        true
    }

    pub fn read_io_mux(&self, off: u32) -> Option<u32> {
        Some(match off {
            0x00 => self.pin_ctrl,
            o if (4..=4 * PADS as u32).contains(&o) && o % 4 == 0 => {
                self.pads[(o / 4 - 1) as usize]
            }
            IO_MUX_DATE => self.io_mux_date,
            _ => return None,
        })
    }

    pub fn write_io_mux(&mut self, off: u32, v: u32, tick: u64) -> bool {
        match off {
            0x00 => self.pin_ctrl = v,
            o if (4..=4 * PADS as u32).contains(&o) && o % 4 == 0 => {
                self.pads[(o / 4 - 1) as usize] = v & 0xFFFF;
            }
            IO_MUX_DATE => self.io_mux_date = v & 0x0FFF_FFFF,
            _ => return false,
        }
        self.note_drives(tick);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `pinMode(n, OUTPUT)` leaves: GPIO function, matrix output,
    /// enable bit.
    fn output(g: &mut Gpio, n: u32) {
        let pad = g.read_io_mux(4 + 4 * n).unwrap();
        g.write_io_mux(4 + 4 * n, (pad & !(7 << 12)) | PIN_FUNC_GPIO << 12, 0);
        g.write_gpio(FUNC0_OUT_SEL_CFG + 4 * n, SIG_GPIO_OUT, 0);
        g.write_gpio(ENABLE_W1TS, 1 << n, 0);
    }

    #[test]
    fn out_of_reset_pads_are_inputs_with_the_strap_and_uart_pulls() {
        let g = Gpio::default();
        assert_eq!(g.drive(8), PadDrive::Released);
        assert_eq!(g.drive(9), PadDrive::PullUp);
        assert_eq!(g.drive(20), PadDrive::PullUp);
        assert_eq!(g.drive(21), PadDrive::High, "U0TXD idles high");
        assert_eq!(g.read_gpio(STRAP), Some(0x0C));
    }

    #[test]
    fn digital_write_drives_the_pad_and_logs_the_tick() {
        let mut g = Gpio::default();
        output(&mut g, 8);
        g.take_changes();
        g.write_gpio(OUT_W1TS, 1 << 8, 1000);
        assert_eq!(g.drive(8), PadDrive::High);
        g.write_gpio(OUT_W1TC, 1 << 8, 2500);
        assert_eq!(
            g.take_changes(),
            [
                PadChange {
                    tick: 1000,
                    pad: 8,
                    drive: PadDrive::High
                },
                PadChange {
                    tick: 2500,
                    pad: 8,
                    drive: PadDrive::Low
                },
            ]
        );
        // Clearing the enable lets go.
        g.write_gpio(ENABLE_W1TC, 1 << 8, 3000);
        assert_eq!(g.drive(8), PadDrive::Released);
    }

    #[test]
    fn a_change_to_a_watched_pad_is_a_hit_and_is_kept_for_the_watcher() {
        let mut g = Gpio::default();
        output(&mut g, 3);
        output(&mut g, 8);
        g.set_watch(1 << 3);
        assert!(!g.take_hit());
        let mark = g.change_mark();
        g.write_gpio(OUT_W1TS, 1 << 8, 100);
        assert!(!g.take_hit(), "pad 8 is not watched");
        g.write_gpio(OUT_W1TS, 1 << 3, 200);
        assert!(g.take_hit());
        assert!(!g.take_hit(), "taking it clears it");
        let since: Vec<(u64, usize)> = g
            .changes_since(mark)
            .iter()
            .map(|c| (c.tick, c.pad))
            .collect();
        assert_eq!(since, [(100, 8), (200, 3)]);
        // The watcher's view does not take them from the host.
        assert_eq!(g.take_changes().len(), 4);
        assert!(g.changes_since(mark).is_empty());
    }

    #[test]
    fn spi_signals_drive_their_pads_and_cs_idles_high() {
        let mut g = Gpio::default();
        output(&mut g, 4);
        output(&mut g, 7);
        g.write_gpio(FUNC0_OUT_SEL_CFG + 4 * 4, SIG_FSPICLK, 0);
        g.write_gpio(FUNC0_OUT_SEL_CFG + 4 * 7, SIG_FSPICS0, 0);
        assert_eq!(g.drive(4), PadDrive::Low, "SCK idles low");
        assert_eq!(g.drive(7), PadDrive::High, "CS idles high");
        g.set_signal(SIG_FSPICLK, true, 10);
        assert_eq!(g.drive(4), PadDrive::High);
    }

    #[test]
    fn the_uart_pads_follow_the_matrix_or_sit_on_their_io_mux_pins() {
        let mut g = Gpio::default();
        // Out of reset UART0 is on its IO MUX pins: TX on GPIO21, RX on 20.
        assert_eq!(g.uart_pads(0), (Some(21), Some(20)));
        assert_eq!(g.uart_pads(1), (None, None));
        // Serial1.begin(9600, SERIAL_8N1, 4, 5): RX through the matrix from
        // pad 4, U1TXD out on pad 5.
        g.write_gpio(FUNC0_IN_SEL_CFG + 4 * 9, 4 | IN_SEL_MATRIX, 0);
        output(&mut g, 5);
        g.write_gpio(FUNC0_OUT_SEL_CFG + 4 * 5, 9, 0);
        assert_eq!(g.uart_pads(1), (Some(5), Some(4)));
    }

    #[test]
    fn an_input_signal_reads_the_pad_the_matrix_routes_to_it() {
        let mut g = Gpio::default();
        // pinMatrixInAttach(5, FSPIQ_IN_IDX, false): pad 5, through the matrix.
        g.write_gpio(FUNC0_IN_SEL_CFG + 4 * SIG_FSPIQ, 5 | IN_SEL_MATRIX, 0);
        assert!(!g.input_signal(SIG_FSPIQ));
        g.set_levels(1 << 5);
        assert!(g.input_signal(SIG_FSPIQ));
        // Inverted, and the two constant inputs.
        g.write_gpio(
            FUNC0_IN_SEL_CFG + 4 * SIG_FSPIQ,
            5 | IN_SEL_MATRIX | IN_INV,
            0,
        );
        assert!(!g.input_signal(SIG_FSPIQ));
        g.write_gpio(FUNC0_IN_SEL_CFG + 4 * SIG_FSPIQ, 0x1E | IN_SEL_MATRIX, 0);
        assert!(g.input_signal(SIG_FSPIQ));
        g.write_gpio(FUNC0_IN_SEL_CFG + 4 * SIG_FSPIQ, 0x1F | IN_SEL_MATRIX, 0);
        assert!(!g.input_signal(SIG_FSPIQ));
    }

    #[test]
    fn a_pad_reads_what_its_own_driver_or_a_linked_pads_driver_puts_on_the_wire() {
        let mut g = Gpio::default();
        output(&mut g, 6);
        // Pad 6 drives high; pad 5 is an input on the same wire.
        g.write_gpio(OUT_W1TS, 1 << 6, 0);
        assert!(!g.pad_level(5), "not linked: the outside level, low");
        assert!(g.pad_level(6), "a pad reads its own drive");
        g.set_links(vec![1 << 5 | 1 << 6]);
        assert!(g.pad_level(5));
        assert_eq!(g.read_gpio(IN).unwrap() >> 5 & 1, 1, "GPIO_IN too");
        g.write_gpio(OUT_W1TC, 1 << 6, 0);
        assert!(!g.pad_level(5));
        // Released, the link leaves the outside level.
        g.write_gpio(ENABLE_W1TC, 1 << 6, 0);
        g.set_levels(1 << 5);
        assert!(g.pad_level(5));
    }

    #[test]
    fn inversion_bits_flip_level_and_enable() {
        let mut g = Gpio::default();
        output(&mut g, 3);
        g.write_gpio(FUNC0_OUT_SEL_CFG + 12, SIG_GPIO_OUT | OUT_INV_SEL, 0);
        assert_eq!(g.drive(3), PadDrive::High, "OUT bit 0, inverted");
        g.write_gpio(
            FUNC0_OUT_SEL_CFG + 12,
            SIG_GPIO_OUT | OEN_SEL | OEN_INV_SEL,
            0,
        );
        assert_eq!(g.drive(3), PadDrive::Released, "enable inverted off");
    }

    #[test]
    fn a_peripheral_signal_drives_the_pad_it_is_routed_to() {
        let mut g = Gpio::default();
        output(&mut g, 3);
        assert_eq!(g.take_changes().len(), 1, "GPIO3 starts driving low");
        g.set_signal(45, true, 10);
        assert!(g.take_changes().is_empty(), "nothing routed yet");
        g.write_gpio(FUNC0_OUT_SEL_CFG + 12, 45, 20);
        assert_eq!(g.drive(3), PadDrive::High);
        g.set_signal(45, false, 30);
        g.set_signal(45, false, 35);
        let changes: Vec<(u64, PadDrive)> =
            g.take_changes().iter().map(|c| (c.tick, c.drive)).collect();
        assert_eq!(changes, vec![(20, PadDrive::High), (30, PadDrive::Low)]);
    }

    #[test]
    fn an_open_drain_pad_releases_instead_of_driving_high() {
        let mut g = Gpio::default();
        output(&mut g, 6);
        g.write_io_mux(4 + 4 * 6, FUN_IE | FUN_PU | 1 << 12, 0);
        g.write_gpio(PIN0 + 4 * 6, PAD_DRIVER, 0);
        g.write_gpio(OUT_W1TS, 1 << 6, 0);
        assert_eq!(g.drive(6), PadDrive::PullUp);
        g.write_gpio(OUT_W1TC, 1 << 6, 0);
        assert_eq!(g.drive(6), PadDrive::Low);
    }

    #[test]
    fn pulls_show_while_not_driving() {
        let mut g = Gpio::default();
        g.write_io_mux(4 + 4 * 4, FUN_IE | FUN_PD | 1 << 12, 0);
        assert_eq!(g.drive(4), PadDrive::PullDown);
        g.write_io_mux(4 + 4 * 4, FUN_IE | FUN_PU | 1 << 12, 0);
        assert_eq!(g.drive(4), PadDrive::PullUp);
    }

    #[test]
    fn inputs_read_only_where_input_is_enabled() {
        let mut g = Gpio::default();
        g.set_levels(1 << 5 | 1 << 6);
        g.write_io_mux(4 + 4 * 6, 1 << 12, 0);
        assert_eq!(g.read_gpio(IN).unwrap() & (1 << 5 | 1 << 6), 1 << 5);
        // U0TXD's pad keeps its input on and reads its own idle-high drive.
        assert_eq!(g.read_gpio(IN).unwrap() >> 21 & 1, 1);
    }

    #[test]
    fn edge_and_level_interrupts() {
        let mut g = Gpio::default();
        // GPIO2 rising, GPIO3 falling, GPIO4 low level; all enabled for the CPU.
        g.write_gpio(PIN0 + 8, 1 << 7 | 1 << 13, 0);
        g.write_gpio(PIN0 + 12, 2 << 7 | 1 << 13, 0);
        g.write_gpio(PIN0 + 16, 4 << 7 | 1 << 13, 0);
        assert_eq!(
            g.read_gpio(STATUS),
            Some(1 << 4),
            "GPIO4 is low from the start"
        );
        g.set_levels(1 << 2 | 1 << 3 | 1 << 4);
        g.write_gpio(STATUS_W1TC, 0xFFFF_FFFF, 0);
        assert_eq!(g.read_gpio(STATUS), Some(0));
        assert!(!g.irq());
        g.set_levels(1 << 2 | 1 << 4);
        assert_eq!(g.read_gpio(STATUS), Some(1 << 3), "GPIO3 fell");
        assert!(g.irq());
        g.set_levels(1 << 4);
        g.set_levels(1 << 2 | 1 << 4);
        assert_eq!(g.read_gpio(STATUS), Some(1 << 3 | 1 << 2), "GPIO2 rose");
        // An interrupt the CPU has not enabled shows in STATUS only.
        g.write_gpio(PIN0 + 8, 1 << 7, 0);
        g.write_gpio(STATUS_W1TC, 1 << 3, 0);
        assert_eq!(g.read_gpio(PCPU_INT), Some(0));
        assert!(!g.irq());
    }
}

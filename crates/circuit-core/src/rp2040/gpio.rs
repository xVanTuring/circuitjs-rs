// SPDX-License-Identifier: GPL-2.0-or-later
//! The RP2040's user GPIO bank: IO_BANK0 (function select, overrides,
//! interrupts) and PADS_BANK0 (pulls, input enable, output disable), for
//! GPIO0..GPIO29. Datasheet §2.19; register layouts and reset values from
//! pico-sdk `hardware/regs/io_bank0.h` and `pads_bank0.h`.
//!
//! Each pin's output and output enable come from the function its
//! `GPIOn_CTRL.FUNCSEL` selects (SIO for `digitalWrite`, or a peripheral
//! that reports its outputs through [`Gpio::set_function_output`]), through
//! the OUTOVER/OEOVER overrides and the pad's output disable. Every change
//! of what a pad drives is logged with its time in nanoseconds, as the
//! Uno's and the ESP32-C3's pins are logged with their clock cycles.
//!
//! Model choices:
//!
//! * A pad driving the wire reads back its own level at once; one that is
//!   not driving reads what the circuit presents ([`Gpio::set_levels`]).
//!   The chip's two-cycle input synchroniser is not modelled.
//! * A pad with both pulls enabled (the bus keeper) is taken as released.

/// Where the blocks sit.
pub const IO_BANK0_BASE: u32 = 0x4001_4000;
pub const PADS_BANK0_BASE: u32 = 0x4001_C000;
pub const PINS: usize = 30;
const PIN_MASK: u32 = (1 << PINS) - 1;

/// GPIO functions (`FUNCSEL` values, datasheet §2.19.2).
pub const FUNC_SPI: usize = 1;
pub const FUNC_UART: usize = 2;
pub const FUNC_I2C: usize = 3;
pub const FUNC_PWM: usize = 4;
pub const FUNC_SIO: usize = 5;
pub const FUNC_PIO0: usize = 6;
pub const FUNC_PIO1: usize = 7;
pub const FUNC_NULL: u32 = 0x1F;
const N_FUNC: usize = 10;

/// PADS_BANK0 GPIO bits.
pub const PAD_PDE: u32 = 1 << 2;
pub const PAD_PUE: u32 = 1 << 3;
pub const PAD_IE: u32 = 1 << 6;
pub const PAD_OD: u32 = 1 << 7;
/// A GPIO pad's reset value: input enabled, 4 mA, pull-down, Schmitt.
pub const PAD_RESET: u32 = 0x56;

/// What a pad does to the wire outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadDrive {
    Low,
    High,
    /// Not driving, with the weak pull-up.
    PullUp,
    /// Not driving, with the weak pull-down.
    PullDown,
    Released,
}

impl PadDrive {
    fn level(self) -> Option<bool> {
        match self {
            PadDrive::High => Some(true),
            PadDrive::Low => Some(false),
            _ => None,
        }
    }
}

/// One change to what the pads drive, stamped with its time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PadChange {
    /// Nanoseconds since power-on (the chip passes its own time in; unlike
    /// clock cycles, it keeps one scale while firmware changes `clk_sys`).
    pub tick: u64,
    pub pad: usize,
    pub drive: PadDrive,
}

/// How many changes are kept for a host that is not collecting them; past
/// that the older half goes.
pub const MAX_PAD_CHANGES: usize = 65_536;

pub struct Gpio {
    ctrl: [u32; PINS],
    pads: [u32; PINS],
    pads_voltage: u32,
    pads_swd: [u32; 2],
    /// INTR0..3's edge latches (the level bits are computed).
    edges: [u32; 4],
    /// PROC0/PROC1/DORMANT_WAKE: INTE and INTF, four registers each.
    inte: [[u32; 4]; 3],
    intf: [[u32; 4]; 3],
    /// Peripheral outputs and output enables, one mask per function.
    fout: [u32; N_FUNC],
    foe: [u32; N_FUNC],
    /// What the circuit presents, one bit per pin.
    levels: u32,
    /// Pins wired to each pin outside the chip (see [`Gpio::set_wired`]).
    wired: [u32; PINS],
    /// The input each pin sees now (after the pad, before INOVER).
    input: u32,
    drive: [PadDrive; PINS],
    changes: Vec<PadChange>,
    logged: u64,
    watch: u32,
    hit: bool,
}

impl Default for Gpio {
    fn default() -> Self {
        let mut g = Gpio {
            ctrl: [FUNC_NULL; PINS],
            pads: [PAD_RESET; PINS],
            pads_voltage: 0,
            pads_swd: [0xDA, 0x5A],
            edges: [0; 4],
            inte: [[0; 4]; 3],
            intf: [[0; 4]; 3],
            fout: [0; N_FUNC],
            foe: [0; N_FUNC],
            levels: 0,
            wired: [0; PINS],
            input: 0,
            drive: [PadDrive::Released; PINS],
            changes: Vec::new(),
            logged: 0,
            watch: 0,
            hit: false,
        };
        for n in 0..PINS {
            g.drive[n] = g.compute_drive(n);
        }
        g.input = g.compute_input();
        g
    }
}

impl Gpio {
    /// IO_BANK0 back to its reset state (RESETS.IO_BANK0), pads and circuit
    /// levels kept.
    pub fn reset_io(&mut self, tick: u64) {
        self.ctrl = [FUNC_NULL; PINS];
        self.edges = [0; 4];
        self.inte = [[0; 4]; 3];
        self.intf = [[0; 4]; 3];
        self.note_drives(tick);
    }

    /// PADS_BANK0 back to its reset state.
    pub fn reset_pads(&mut self, tick: u64) {
        self.pads = [PAD_RESET; PINS];
        self.pads_voltage = 0;
        self.pads_swd = [0xDA, 0x5A];
        self.note_drives(tick);
    }

    pub fn funcsel(&self, n: usize) -> usize {
        (self.ctrl[n] & 0x1F) as usize
    }

    /// The pins whose function is `func`, as a mask.
    pub fn pins_with_function(&self, func: usize) -> u32 {
        (0..PINS)
            .filter(|&n| self.funcsel(n) == func)
            .fold(0, |m, n| m | 1 << n)
    }

    /// The function's output and enable before the overrides.
    fn peripheral_out(&self, n: usize, sio_out: u32, sio_oe: u32) -> (bool, bool) {
        match self.funcsel(n) {
            FUNC_SIO => (sio_out >> n & 1 != 0, sio_oe >> n & 1 != 0),
            f if f < N_FUNC => (self.fout[f] >> n & 1 != 0, self.foe[f] >> n & 1 != 0),
            _ => (false, false),
        }
    }

    fn compute_drive(&self, n: usize) -> PadDrive {
        self.compute_drive_with(n, self.fout[FUNC_SIO], self.foe[FUNC_SIO])
    }

    fn compute_drive_with(&self, n: usize, sio_out: u32, sio_oe: u32) -> PadDrive {
        let (out, oe) = self.peripheral_out(n, sio_out, sio_oe);
        let ctrl = self.ctrl[n];
        let out = match ctrl >> 8 & 3 {
            0 => out,
            1 => !out,
            2 => false,
            _ => true,
        };
        let oe = match ctrl >> 12 & 3 {
            0 => oe,
            1 => !oe,
            2 => false,
            _ => true,
        };
        let pad = self.pads[n];
        if oe && pad & PAD_OD == 0 {
            return if out { PadDrive::High } else { PadDrive::Low };
        }
        match (pad & PAD_PUE != 0, pad & PAD_PDE != 0) {
            (true, false) => PadDrive::PullUp,
            (false, true) => PadDrive::PullDown,
            _ => PadDrive::Released,
        }
    }

    /// The level each pin's input sees: its own drive if it drives, what
    /// the circuit presents otherwise; zero where the input is disabled.
    fn compute_input(&self) -> u32 {
        (0..PINS).fold(0, |m, n| {
            // A pin wired to another pin that drives reads that pin's level
            // at once, rather than at the next timestep boundary.
            let partner = || {
                let peers = self.wired[n];
                (0..PINS)
                    .filter(|&p| peers >> p & 1 != 0)
                    .find_map(|p| self.drive[p].level())
            };
            let level = self.drive[n]
                .level()
                .or_else(partner)
                .unwrap_or(self.levels >> n & 1 != 0);
            let on = level && self.pads[n] & PAD_IE != 0;
            m | (on as u32) << n
        })
    }

    /// Which pins are wired together outside the chip: bit p of
    /// `groups[n]` says pin p shares pin n's node.
    pub fn set_wired(&mut self, groups: [u32; PINS]) {
        if groups != self.wired {
            self.wired = groups;
            self.update_input();
        }
    }

    /// Whether pins `a` and `b` are wired together.
    pub fn wired_together(&self, a: usize, b: usize) -> bool {
        self.wired[a] >> b & 1 != 0
    }

    /// Recompute inputs, latching edges for the interrupt logic.
    fn update_input(&mut self) {
        let new = self.compute_input();
        let changed = new ^ self.input;
        if changed != 0 {
            for n in 0..PINS {
                if changed >> n & 1 != 0 {
                    // EDGE_HIGH is bit 3, EDGE_LOW bit 2 of the pin's nibble.
                    let bit = if new >> n & 1 != 0 { 8 } else { 4 };
                    self.edges[n / 8] |= bit << (4 * (n % 8));
                }
            }
        }
        self.input = new;
    }

    /// Recompute every pad with the SIO outputs, logging changes at `tick`.
    pub fn set_sio(&mut self, out: u32, oe: u32, tick: u64) {
        if self.fout[FUNC_SIO] == out && self.foe[FUNC_SIO] == oe {
            return;
        }
        self.fout[FUNC_SIO] = out;
        self.foe[FUNC_SIO] = oe;
        self.note_drives(tick);
    }

    /// A peripheral's output for `pin` under function `func` is now `out`,
    /// enabled or not, from cycle `tick`.
    pub fn set_function_output(&mut self, func: usize, pin: usize, out: bool, oe: bool, tick: u64) {
        let bit = 1 << pin;
        let fo = if out {
            self.fout[func] | bit
        } else {
            self.fout[func] & !bit
        };
        let fe = if oe {
            self.foe[func] | bit
        } else {
            self.foe[func] & !bit
        };
        if fo == self.fout[func] && fe == self.foe[func] {
            return;
        }
        self.fout[func] = fo;
        self.foe[func] = fe;
        if self.funcsel(pin) == func {
            self.note_pin(pin, tick);
            self.update_input();
        }
    }

    fn note_pin(&mut self, n: usize, tick: u64) {
        let d = self.compute_drive(n);
        if d == self.drive[n] {
            return;
        }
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

    /// Recompute every pad and log what changed at `tick`.
    fn note_drives(&mut self, tick: u64) {
        for n in 0..PINS {
            self.note_pin(n, tick);
        }
        self.update_input();
    }

    /// What pin `n` drives now.
    pub fn drive(&self, n: usize) -> PadDrive {
        self.drive[n]
    }

    /// The pad register of pin `n`.
    pub fn pad(&self, n: usize) -> u32 {
        self.pads[n]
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

    /// Report a change to any of these pins through [`Gpio::take_hit`].
    pub fn set_watch(&mut self, mask: u32) {
        self.watch = mask;
        self.hit = false;
    }

    /// Whether a watched pin has changed since the last call.
    pub fn take_hit(&mut self) -> bool {
        std::mem::take(&mut self.hit)
    }

    /// The levels the circuit presents, as last set.
    pub fn levels(&self) -> u32 {
        self.levels
    }

    /// The levels the circuit presents on the pins.
    pub fn set_levels(&mut self, levels: u32) {
        self.levels = levels & PIN_MASK;
        self.update_input();
    }

    /// What `GPIO_IN` reads: the inputs through INOVER.
    pub fn gpio_in(&self) -> u32 {
        (0..PINS).fold(0, |m, n| {
            let v = self.input >> n & 1 != 0;
            let v = match self.ctrl[n] >> 16 & 3 {
                0 => v,
                1 => !v,
                2 => false,
                _ => true,
            };
            m | (v as u32) << n
        })
    }

    /// INTRn: the edge latches, and the level bits as the inputs stand
    /// (through IRQOVER).
    fn intr(&self, reg: usize) -> u32 {
        let mut v = self.edges[reg];
        for k in 0..8 {
            let n = reg * 8 + k;
            if n >= PINS {
                break;
            }
            let level = self.input >> n & 1 != 0;
            let level = match self.ctrl[n] >> 28 & 3 {
                0 => level,
                1 => !level,
                2 => false,
                _ => true,
            };
            v |= (if level { 2 } else { 1 }) << (4 * k);
        }
        v
    }

    /// Interrupt status after masking and forcing, for proc `p` (2 is the
    /// dormant wake block).
    fn ints(&self, p: usize, reg: usize) -> u32 {
        (self.intr(reg) & self.inte[p][reg]) | self.intf[p][reg]
    }

    /// IO_IRQ_BANK0 as core `p` sees it.
    pub fn irq(&self, p: usize) -> bool {
        (0..4).any(|r| self.ints(p, r) != 0)
    }

    pub fn read_io(&self, off: u32, sio_out: u32, sio_oe: u32) -> Option<u32> {
        let o = off as usize;
        Some(match off {
            0x000..=0x0EC => {
                let n = o / 8;
                if o % 8 == 4 {
                    self.ctrl[n]
                } else {
                    let (out, oe) = self.peripheral_out(n, sio_out, sio_oe);
                    let d = self.drive[n];
                    let inp = self.input >> n & 1;
                    (out as u32) << 8
                        | ((d == PadDrive::High) as u32) << 9
                        | (oe as u32) << 12
                        | (d.level().is_some() as u32) << 13
                        | inp << 17
                        | (self.gpio_in() >> n & 1) << 19
                }
            }
            0x0F0..=0x0FC => self.intr((o - 0xF0) / 4),
            0x100..=0x18C => {
                let block = (o - 0x100) / 0x30;
                let r = (o - 0x100) % 0x30;
                let reg = r % 0x10 / 4;
                match r / 0x10 {
                    0 => self.inte[block][reg],
                    1 => self.intf[block][reg],
                    _ => self.ints(block, reg),
                }
            }
            _ => return None,
        })
    }

    pub fn write_io(&mut self, off: u32, v: u32, tick: u64) -> bool {
        let o = off as usize;
        match off {
            0x000..=0x0EC => {
                if o % 8 == 4 {
                    self.ctrl[o / 8] = v & 0x3033_331F;
                    self.note_drives(tick);
                }
            }
            0x0F0..=0x0FC => {
                // Edge bits are write-one-to-clear.
                self.edges[(o - 0xF0) / 4] &= !(v & 0xCCCC_CCCC);
            }
            0x100..=0x18C => {
                let block = (o - 0x100) / 0x30;
                let r = (o - 0x100) % 0x30;
                let reg = r % 0x10 / 4;
                match r / 0x10 {
                    0 => self.inte[block][reg] = v,
                    1 => self.intf[block][reg] = v,
                    _ => {}
                }
            }
            _ => return false,
        }
        true
    }

    pub fn read_pads(&self, off: u32) -> Option<u32> {
        Some(match off {
            0x00 => self.pads_voltage,
            0x04..=0x78 => self.pads[(off as usize - 4) / 4],
            0x7C => self.pads_swd[0],
            0x80 => self.pads_swd[1],
            _ => return None,
        })
    }

    pub fn write_pads(&mut self, off: u32, v: u32, tick: u64) -> bool {
        match off {
            0x00 => self.pads_voltage = v & 1,
            0x04..=0x78 => {
                self.pads[(off as usize - 4) / 4] = v & 0xFF;
                self.note_drives(tick);
            }
            0x7C => self.pads_swd[0] = v & 0xFF,
            0x80 => self.pads_swd[1] = v & 0xFF,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: fn(usize) -> u32 = |n| 8 * n as u32 + 4;
    const PAD: fn(usize) -> u32 = |n| 4 + 4 * n as u32;

    #[test]
    fn pads_reset_with_the_pull_down_and_no_function() {
        let g = Gpio::default();
        assert_eq!(g.drive(0), PadDrive::PullDown);
        assert_eq!(g.read_io(CTRL(7), 0, 0), Some(0x1F));
        assert_eq!(g.read_pads(PAD(7)), Some(0x56));
    }

    #[test]
    fn sio_drives_a_pin_selected_for_it_and_logs_the_change() {
        let mut g = Gpio::default();
        // gpio_init(25); gpio_set_dir(25, out); gpio_put(25, 1).
        g.write_io(CTRL(25), FUNC_SIO as u32, 10);
        g.set_sio(1 << 25, 1 << 25, 20);
        assert_eq!(g.drive(25), PadDrive::High);
        assert_eq!(g.gpio_in() >> 25 & 1, 1, "an output reads back its level");
        g.set_sio(0, 1 << 25, 30);
        assert_eq!(
            g.take_changes(),
            vec![
                PadChange {
                    tick: 20,
                    pad: 25,
                    drive: PadDrive::High
                },
                PadChange {
                    tick: 30,
                    pad: 25,
                    drive: PadDrive::Low
                },
            ]
        );
        // Another pin with SIO output enabled but no FUNCSEL stays off.
        g.set_sio(1 << 3, 1 << 3, 40);
        assert_eq!(g.drive(3), PadDrive::PullDown);
    }

    #[test]
    fn overrides_and_output_disable_apply() {
        let mut g = Gpio::default();
        g.write_io(CTRL(2), FUNC_SIO as u32, 0);
        g.set_sio(0, 1 << 2, 0);
        assert_eq!(g.drive(2), PadDrive::Low);
        // OUTOVER = 1 inverts.
        g.write_io(CTRL(2), FUNC_SIO as u32 | 1 << 8, 0);
        assert_eq!(g.drive(2), PadDrive::High);
        // Pad OD: released, with the pull-up if chosen.
        g.write_pads(PAD(2), PAD_IE | PAD_PUE | PAD_OD, 0);
        assert_eq!(g.drive(2), PadDrive::PullUp);
        // OEOVER = 2 disables regardless.
        g.write_pads(PAD(2), PAD_IE, 0);
        g.write_io(CTRL(2), FUNC_SIO as u32 | 2 << 12, 0);
        assert_eq!(g.drive(2), PadDrive::Released);
    }

    #[test]
    fn inputs_follow_the_circuit_and_latch_edges() {
        let mut g = Gpio::default();
        g.write_io(CTRL(9), FUNC_SIO as u32, 0);
        g.set_levels(1 << 9);
        assert_eq!(g.gpio_in() >> 9 & 1, 1);
        // INTR1 nibble 1 (GPIO9): LEVEL_HIGH (bit 1) and EDGE_HIGH (bit 3).
        assert_eq!(g.read_io(0xF4, 0, 0).unwrap() >> 4 & 0xF, 0b1010);
        assert!(!g.irq(0), "nothing enabled");
        // PROC0_INTE1: GPIO9 EDGE_HIGH.
        g.write_io(0x104, 8 << 4, 0);
        assert!(g.irq(0));
        assert_eq!(g.read_io(0x124, 0, 0), Some(8 << 4));
        g.write_io(0xF4, 8 << 4, 0);
        assert!(!g.irq(0), "cleared");
        g.set_levels(0);
        assert_eq!(g.read_io(0xF4, 0, 0).unwrap() >> 4 & 0xF, 0b0101);
        // Input disabled: reads low whatever the circuit does.
        g.write_pads(PAD(9), 0, 0);
        g.set_levels(1 << 9);
        assert_eq!(g.gpio_in() >> 9 & 1, 0);
    }

    #[test]
    fn peripheral_functions_drive_their_pins() {
        let mut g = Gpio::default();
        g.set_function_output(FUNC_UART, 0, true, true, 5);
        assert_eq!(g.drive(0), PadDrive::PullDown, "not selected yet");
        g.write_io(CTRL(0), FUNC_UART as u32, 6);
        assert_eq!(g.drive(0), PadDrive::High);
        assert_eq!(g.pins_with_function(FUNC_UART), 1);
    }

    #[test]
    fn a_watched_change_is_a_hit() {
        let mut g = Gpio::default();
        g.write_io(CTRL(4), FUNC_SIO as u32, 0);
        g.set_watch(1 << 4);
        let mark = g.change_mark();
        g.set_sio(0, 1 << 4, 7);
        assert!(g.take_hit());
        assert!(!g.take_hit());
        assert_eq!(g.changes_since(mark).len(), 1);
    }
}

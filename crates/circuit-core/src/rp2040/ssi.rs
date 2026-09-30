// SPDX-License-Identifier: GPL-2.0-or-later
//! The XIP SSI (a Synopsys DW_apb_ssi, datasheet §4.10; pico-sdk
//! `hardware/regs/ssi.h`) and the flash chip behind it, as far as boot2 and
//! the SDK's direct flash commands need.
//!
//! Model choices:
//!
//! * Execute-in-place reads do not go through here: the bus reads the flash
//!   image directly whatever the SSI is configured for. The SSI only answers
//!   software that pushes bytes through DR0 in serial mode.
//! * Transfers complete at once: the transmit FIFO is always empty, never
//!   busy, and every byte pushed puts one byte in the receive FIFO.
//! * The flash chip (a Winbond W25Q16JV, the Pico's) knows the status
//!   register commands boot2 uses (05h, 35h, 06h, 01h), JEDEC ID (9Fh),
//!   the unique ID (4Bh) and plain reads (03h). A command starts with the
//!   first byte after chip select goes low: when software forces chip select
//!   through IO_QSPI, that is the force; otherwise it is the first byte
//!   pushed while the receive FIFO is empty, which is how boot2's
//!   `read_flash_sreg` (two pushes, then two pops) frames its commands.
//!   Programming and erasing go through the bootrom functions instead
//!   (`rom.rs`), which edit the flash image directly.

use std::collections::VecDeque;

pub const BASE: u32 = 0x1800_0000;

/// The flash chip's JEDEC ID (manufacturer Winbond, type, 16 Mbit) and the
/// unique ID this model reports ("PICOSIM1").
pub const JEDEC_ID: [u8; 3] = [0xEF, 0x40, 0x15];
pub const UNIQUE_ID: [u8; 8] = *b"PICOSIM1";

#[derive(Clone, Debug)]
pub struct Ssi {
    regs: [u32; 0x40],
    rx: VecDeque<u32>,
    /// The command being clocked out, and the byte index within it.
    cmd: Option<u8>,
    index: usize,
    /// Status register 1 (write enable latch in bit 1) and 2 (QE in bit 1).
    sr1: u8,
    sr2: u8,
    /// Chip select forced through IO_QSPI: Some(low).
    forced_cs: Option<bool>,
}

impl Default for Ssi {
    fn default() -> Self {
        let mut regs = [0; 0x40];
        regs[0x58 / 4] = 0x5153_5049;
        regs[0x5C / 4] = 0x3430_312A;
        regs[0xF4 / 4] = 0x0300_0000;
        Ssi {
            regs,
            rx: VecDeque::new(),
            cmd: None,
            index: 0,
            sr1: 0,
            sr2: 0,
            forced_cs: None,
        }
    }
}

impl Ssi {
    /// Chip select as IO_QSPI's `GPIO_QSPI_SS_CTRL.OUTOVER` forces it:
    /// `Some(true)` driven low, `Some(false)` high, `None` left to the SSI.
    pub fn force_cs(&mut self, low: Option<bool>) {
        if low != self.forced_cs {
            // Any edge of chip select ends a command.
            self.cmd = None;
            self.index = 0;
        }
        self.forced_cs = low;
    }

    /// The byte the flash shifts out for byte `index` of command `cmd`.
    fn respond(&mut self, cmd: u8, index: usize, byte: u8, flash: &[u8]) -> u8 {
        match cmd {
            0x05 => self.sr1,
            0x35 => self.sr2,
            0x06 => {
                self.sr1 |= 2;
                0
            }
            0x04 => {
                self.sr1 &= !2;
                0
            }
            // Write status: needs the write enable latch; the first data
            // byte is status 1 (WIP and WEL are not writable), the second
            // status 2; the latch clears when the command completes.
            0x01 if self.sr1 & 2 != 0 => {
                match index {
                    1 => self.sr1 = byte & !3 | 2,
                    2 => {
                        self.sr2 = byte;
                        self.sr1 &= !2;
                    }
                    _ => {}
                }
                0
            }
            0x9F => index
                .checked_sub(1)
                .and_then(|i| JEDEC_ID.get(i).copied())
                .unwrap_or(0),
            // 4Bh: four dummy bytes, then the 64-bit ID.
            0x4B => index
                .checked_sub(5)
                .and_then(|i| UNIQUE_ID.get(i).copied())
                .unwrap_or(0),
            0x03 => {
                if (1..=3).contains(&index) {
                    // Address bytes: accumulated in the scratch register.
                    let a = &mut self.regs[0x3F];
                    *a = (*a << 8 | u32::from(byte)) & 0x00FF_FFFF;
                    0
                } else if index > 3 {
                    let at = self.regs[0x3F] as usize + index - 4;
                    flash.get(at % flash.len().max(1)).copied().unwrap_or(0xFF)
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    fn push(&mut self, byte: u8, flash: &[u8]) {
        let starts = match self.forced_cs {
            Some(_) => self.cmd.is_none(),
            None => self.rx.is_empty(),
        };
        if starts {
            self.cmd = Some(byte);
            self.index = 0;
            self.regs[0x3F] = 0;
        }
        let cmd = self.cmd.unwrap_or(byte);
        let out = self.respond(cmd, self.index, byte, flash);
        self.index += 1;
        if self.rx.len() < 16 {
            self.rx.push_back(u32::from(out));
        }
    }

    pub fn read(&mut self, off: u32) -> Option<u32> {
        Some(match off {
            0x20 => 0,
            0x24 => self.rx.len() as u32,
            // SR: TFE and TFNF always; RFNE when there is something to read.
            0x28 => 0b110 | (!self.rx.is_empty() as u32) << 3,
            0x60..=0x9C => self.rx.pop_front().unwrap_or(0),
            _ if off < 0x100 => self.regs[(off / 4) as usize],
            _ => return None,
        })
    }

    pub fn write(&mut self, off: u32, v: u32, flash: &[u8]) -> bool {
        match off {
            0x08 => {
                self.regs[2] = v & 1;
                if v & 1 == 0 {
                    // Disabling the SSI clears its FIFOs.
                    self.rx.clear();
                    self.cmd = None;
                }
            }
            0x60..=0x9C => {
                if self.regs[2] & 1 != 0 {
                    self.push(v as u8, flash);
                }
            }
            0x20 | 0x24 | 0x28 | 0x58 | 0x5C => {}
            _ if off < 0xFC => self.regs[(off / 4) as usize] = v,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// boot2's `read_flash_sreg`: push the command twice, pop twice.
    fn read_sreg(s: &mut Ssi, cmd: u8) -> u32 {
        s.write(0x60, cmd.into(), &[]);
        s.write(0x60, cmd.into(), &[]);
        assert_eq!(s.read(0x28).unwrap() & 1, 0, "never busy");
        s.read(0x60);
        s.read(0x60).unwrap()
    }

    #[test]
    fn boot2_programs_the_quad_enable_bit() {
        let mut s = Ssi::default();
        s.write(0x08, 1, &[]);
        assert_eq!(read_sreg(&mut s, 0x35), 0, "QE clear on a fresh chip");
        // Write enable; then write status 1 = 0, status 2 = 0x02.
        s.write(0x60, 0x06, &[]);
        s.read(0x60);
        for b in [0x01, 0x00, 0x02] {
            s.write(0x60, b, &[]);
        }
        for _ in 0..3 {
            s.read(0x60);
        }
        assert_eq!(read_sreg(&mut s, 0x05) & 1, 0, "not busy");
        assert_eq!(read_sreg(&mut s, 0x35), 2, "QE set");
    }

    #[test]
    fn forced_chip_select_frames_the_unique_id_command() {
        let mut s = Ssi::default();
        s.write(0x08, 1, &[]);
        s.force_cs(Some(true));
        let mut got = Vec::new();
        for i in 0..13 {
            s.write(0x60, if i == 0 { 0x4B } else { 0 }, &[]);
            got.push(s.read(0x60).unwrap() as u8);
        }
        s.force_cs(Some(false));
        assert_eq!(&got[5..], &UNIQUE_ID);
        // A read command returns flash contents from its address.
        s.force_cs(Some(true));
        let flash = [10u8, 11, 12, 13];
        let mut got = Vec::new();
        for b in [0x03, 0, 0, 1, 0, 0] {
            s.write(0x60, b, &flash);
            got.push(s.read(0x60).unwrap() as u8);
        }
        assert_eq!(&got[4..], &[11, 12]);
    }
}

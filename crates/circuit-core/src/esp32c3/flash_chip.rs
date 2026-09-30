// SPDX-License-Identifier: GPL-2.0-or-later
//! The SPI NOR flash chip on the other side of the SPI0/SPI1 controllers.
//!
//! The command set is the common one serial NOR flash parts share (JEDEC
//! JESD216 for the identification and discovery commands; the status
//! register layout and program/erase commands as the GigaDevice GD25Q and
//! XMC XM25QH datasheets give them), which is also what ESP-IDF's generic
//! chip driver (`spi_flash_chip_generic.c`) sends: `RDID` to size the chip,
//! `WREN` then a check of the WEL bit before every program or erase, the
//! 16-bit status write to set the QE bit for quad reads.
//!
//! The part reports itself as a 4 MiB XMC XM25QH32 (JEDEC ID `20 40 16`),
//! a part Espressif fits to its modules, which ESP-IDF drives with the
//! generic driver.
//!
//! Program and erase take no time: the write-in-progress bit is never seen
//! set, so software that polls it moves on at once. Block protection bits
//! are stored but protect nothing.

/// Manufacturer, memory type, capacity (2^22 bytes).
pub const JEDEC_ID: [u8; 3] = [0x20, 0x40, 0x16];

pub const CMD_WRSR: u8 = 0x01;
pub const CMD_PP: u8 = 0x02;
pub const CMD_READ: u8 = 0x03;
pub const CMD_WRDI: u8 = 0x04;
pub const CMD_RDSR: u8 = 0x05;
pub const CMD_WREN: u8 = 0x06;
pub const CMD_FAST_READ: u8 = 0x0B;
pub const CMD_RDSR3: u8 = 0x15;
pub const CMD_SE: u8 = 0x20;
pub const CMD_WRSR2: u8 = 0x31;
pub const CMD_QPP: u8 = 0x32;
pub const CMD_RDSR2: u8 = 0x35;
pub const CMD_DOR: u8 = 0x3B;
pub const CMD_RUID: u8 = 0x4B;
pub const CMD_WREN_VOLATILE: u8 = 0x50;
pub const CMD_BE32: u8 = 0x52;
pub const CMD_RDSFDP: u8 = 0x5A;
pub const CMD_CE_ALT: u8 = 0x60;
pub const CMD_QOR: u8 = 0x6B;
pub const CMD_RDID: u8 = 0x9F;
pub const CMD_RES: u8 = 0xAB;
pub const CMD_DP: u8 = 0xB9;
pub const CMD_DIOR: u8 = 0xBB;
pub const CMD_CE: u8 = 0xC7;
pub const CMD_BE64: u8 = 0xD8;
pub const CMD_QIOR: u8 = 0xEB;

/// Status register 1: write in progress, write enable latch.
pub const SR_WIP: u32 = 1 << 0;
pub const SR_WEL: u32 = 1 << 1;
/// Bits software can write: BP0-BP4 and SRP0 in register 1, SRP1, QE, the
/// lock bits and CMP in register 2.
const SR1_WRITABLE: u32 = 0xFC;
const SR2_WRITABLE: u32 = 0x7B;

/// The unique ID `RUID` returns (eight bytes after four dummy bytes).
const UNIQUE_ID: [u8; 8] = [0x43, 0x69, 0x72, 0x63, 0x75, 0x69, 0x74, 0x31];

#[derive(Default)]
pub struct FlashChip {
    /// Status registers 1, 2, 3 in bytes 0, 1, 2.
    status: u32,
    powered_down: bool,
}

impl FlashChip {
    pub fn status(&self) -> u32 {
        self.status
    }

    /// The WEL bit gates the next program, erase or status write, which
    /// clears it.
    fn take_write_enable(&mut self) -> bool {
        let enabled = self.status & SR_WEL != 0;
        self.status &= !SR_WEL;
        enabled
    }

    fn fill(flash: &mut [u8], from: usize, len: usize) {
        let end = (from + len).min(flash.len());
        if from < end {
            flash[from..end].fill(0xFF);
        }
    }

    /// One transaction: `cmd`, then the address (if the controller sends
    /// one), then `mosi`; returns `miso_len` bytes clocked back.
    pub fn transact(
        &mut self,
        flash: &mut [u8],
        cmd: u8,
        addr: Option<u32>,
        mosi: &[u8],
        miso_len: usize,
    ) -> Vec<u8> {
        let size = flash.len();
        let at = addr.unwrap_or(0) as usize % size.max(1);
        let reply = |bytes: &[u8]| -> Vec<u8> {
            (0..miso_len)
                .map(|k| bytes.get(k).copied().unwrap_or(0xFF))
                .collect()
        };
        if self.powered_down && cmd != CMD_RES {
            return vec![0xFF; miso_len];
        }
        match cmd {
            CMD_WREN | CMD_WREN_VOLATILE => self.status |= SR_WEL,
            CMD_WRDI => self.status &= !SR_WEL,
            CMD_RDSR => return vec![self.status as u8; miso_len],
            CMD_RDSR2 => return vec![(self.status >> 8) as u8; miso_len],
            CMD_RDSR3 => return vec![(self.status >> 16) as u8; miso_len],
            CMD_WRSR => {
                if self.take_write_enable() {
                    if let Some(&b) = mosi.first() {
                        self.status = (self.status & !SR1_WRITABLE) | (b as u32 & SR1_WRITABLE);
                    }
                    if let Some(&b) = mosi.get(1) {
                        let v = (b as u32 & SR2_WRITABLE) << 8;
                        self.status = (self.status & !(SR2_WRITABLE << 8)) | v;
                    }
                }
            }
            CMD_WRSR2 => {
                if self.take_write_enable() {
                    if let Some(&b) = mosi.first() {
                        let v = (b as u32 & SR2_WRITABLE) << 8;
                        self.status = (self.status & !(SR2_WRITABLE << 8)) | v;
                    }
                }
            }
            CMD_RDID => return reply(&JEDEC_ID),
            CMD_READ | CMD_FAST_READ | CMD_DOR | CMD_QOR | CMD_DIOR | CMD_QIOR => {
                return (0..miso_len).map(|k| flash[(at + k) % size]).collect();
            }
            CMD_PP | CMD_QPP => {
                if self.take_write_enable() {
                    for (k, b) in mosi.iter().enumerate() {
                        // Programming only clears bits.
                        flash[(at + k) % size] &= b;
                    }
                }
            }
            CMD_SE => {
                if self.take_write_enable() {
                    Self::fill(flash, at & !0xFFF, 0x1000);
                }
            }
            CMD_BE32 => {
                if self.take_write_enable() {
                    Self::fill(flash, at & !0x7FFF, 0x8000);
                }
            }
            CMD_BE64 => {
                if self.take_write_enable() {
                    Self::fill(flash, at & !0xFFFF, 0x1_0000);
                }
            }
            CMD_CE | CMD_CE_ALT => {
                if self.take_write_enable() {
                    Self::fill(flash, 0, size);
                }
            }
            CMD_DP => self.powered_down = true,
            CMD_RES => {
                self.powered_down = false;
                return reply(&[JEDEC_ID[2] - 1]);
            }
            CMD_RUID => {
                let mut v = vec![0u8; 4];
                v.extend_from_slice(&UNIQUE_ID);
                return reply(&v);
            }
            // No SFDP table: all ones reads as "no parameter header".
            CMD_RDSFDP => return vec![0xFF; miso_len],
            _ => {}
        }
        vec![0xFF; miso_len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chip() -> (FlashChip, Vec<u8>) {
        (FlashChip::default(), vec![0xFF; 0x2_0000])
    }

    #[test]
    fn rdid_reports_a_4_mib_part() {
        let (mut c, mut f) = chip();
        assert_eq!(c.transact(&mut f, CMD_RDID, None, &[], 3), JEDEC_ID);
        // The capacity byte is the log2 of the size: 2^22 = 4 MiB.
        assert_eq!(1usize << JEDEC_ID[2], 4 << 20);
    }

    #[test]
    fn program_needs_write_enable_clears_bits_and_uses_it_up() {
        let (mut c, mut f) = chip();
        c.transact(&mut f, CMD_PP, Some(0x100), &[0x0F], 0);
        assert_eq!(f[0x100], 0xFF, "no WEL, no write");
        c.transact(&mut f, CMD_WREN, None, &[], 0);
        assert_eq!(c.transact(&mut f, CMD_RDSR, None, &[], 1), [SR_WEL as u8]);
        c.transact(&mut f, CMD_PP, Some(0x100), &[0x0F, 0xF0], 0);
        assert_eq!(&f[0x100..0x102], &[0x0F, 0xF0]);
        assert_eq!(c.status() & SR_WEL, 0);
        // A second program ANDs into what is there.
        c.transact(&mut f, CMD_WREN, None, &[], 0);
        c.transact(&mut f, CMD_PP, Some(0x100), &[0xF3], 0);
        assert_eq!(f[0x100], 0x03);
    }

    #[test]
    fn erases_cover_their_aligned_block() {
        let (mut c, mut f) = chip();
        f.fill(0);
        c.transact(&mut f, CMD_WREN, None, &[], 0);
        c.transact(&mut f, CMD_SE, Some(0x1234), &[], 0);
        assert_eq!(f[0x0FFF], 0);
        assert!(f[0x1000..0x2000].iter().all(|&b| b == 0xFF));
        assert_eq!(f[0x2000], 0);
        c.transact(&mut f, CMD_WREN, None, &[], 0);
        c.transact(&mut f, CMD_BE64, Some(0x1_8000), &[], 0);
        assert_eq!(f[0xFFFF], 0);
        assert!(f[0x1_0000..].iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn reads_come_from_the_address_and_wrap() {
        let (mut c, mut f) = chip();
        f[0x1_FFFF] = 0x11;
        f[0] = 0x22;
        let got = c.transact(&mut f, CMD_FAST_READ, Some(0x1_FFFF), &[], 2);
        assert_eq!(got, [0x11, 0x22]);
    }

    #[test]
    fn the_16_bit_status_write_sets_qe() {
        let (mut c, mut f) = chip();
        c.transact(&mut f, CMD_WREN, None, &[], 0);
        // QE is bit 9 of the 16-bit status: bit 1 of register 2.
        c.transact(&mut f, CMD_WRSR, None, &[0x00, 0x02], 0);
        assert_eq!(c.transact(&mut f, CMD_RDSR2, None, &[], 1), [0x02]);
        // WIP and WEL cannot be written.
        c.transact(&mut f, CMD_WREN, None, &[], 0);
        c.transact(&mut f, CMD_WRSR, None, &[0x03], 0);
        assert_eq!(c.status() & 0xFF, 0);
    }

    #[test]
    fn a_powered_down_part_answers_only_release() {
        let (mut c, mut f) = chip();
        c.transact(&mut f, CMD_DP, None, &[], 0);
        assert_eq!(c.transact(&mut f, CMD_RDID, None, &[], 3), [0xFF; 3]);
        assert_eq!(c.transact(&mut f, CMD_RES, None, &[], 1), [0x15]);
        assert_eq!(c.transact(&mut f, CMD_RDID, None, &[], 3), JEDEC_ID);
    }
}

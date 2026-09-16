// SPDX-License-Identifier: GPL-2.0-or-later
//! The SPI0 and SPI1 memory controllers (`SPI_MEM`).
//!
//! Register layout and reset values are from
//! `soc/esp32c3/register/soc/spi_mem_reg.h`; how software runs a transaction
//! is from `hal/esp32c3/include/hal/spimem_flash_ll.h` and ESP-IDF's
//! `bootloader_flash_execute_command_common`: set up the command, address,
//! dummy and data phases in `USER`/`USER1`/`USER2`/`ADDR`/`MOSI_DLEN`/
//! `MISO_DLEN`, put outgoing bytes in `W0..W15` (little-endian, 64 bytes),
//! write `CMD`, poll until `CMD` reads 0, take the reply from `W0..W15`.
//!
//! SPI1 carries software's flash commands. Besides the user-defined
//! transaction (`SPI_MEM_USR`), `CMD` has one bit per built-in operation —
//! write enable/disable, read ID, read/write status, page program, sector,
//! block and chip erase, power down and release — each sent with the
//! address in `ADDR` (for page program, the low 24 bits, with the length in
//! the top byte). Every transaction finishes at once. SPI0 belongs to the
//! cache: its registers are stored, and flash reads through the MMU do not
//! go through them.

use super::flash_chip::{self, FlashChip};

pub const SPI1_BASE: u32 = 0x6000_2000;
pub const SPI0_BASE: u32 = 0x6000_3000;

pub const CMD: u32 = 0x000;
pub const ADDR: u32 = 0x004;
pub const USER: u32 = 0x018;
pub const USER1: u32 = 0x01C;
pub const USER2: u32 = 0x020;
pub const MOSI_DLEN: u32 = 0x024;
pub const MISO_DLEN: u32 = 0x028;
pub const RD_STATUS: u32 = 0x02C;
pub const W0: u32 = 0x058;
pub const W15: u32 = 0x094;
pub const INT_ENA: u32 = 0x0C0;
pub const INT_CLR: u32 = 0x0C4;
pub const INT_RAW: u32 = 0x0C8;
pub const INT_ST: u32 = 0x0CC;
pub const DATE: u32 = 0x3FC;

// CMD bits.
pub const CMD_FLASH_READ: u32 = 1 << 31;
pub const CMD_FLASH_WREN: u32 = 1 << 30;
pub const CMD_FLASH_WRDI: u32 = 1 << 29;
pub const CMD_FLASH_RDID: u32 = 1 << 28;
pub const CMD_FLASH_RDSR: u32 = 1 << 27;
pub const CMD_FLASH_WRSR: u32 = 1 << 26;
pub const CMD_FLASH_PP: u32 = 1 << 25;
pub const CMD_FLASH_SE: u32 = 1 << 24;
pub const CMD_FLASH_BE: u32 = 1 << 23;
pub const CMD_FLASH_CE: u32 = 1 << 22;
pub const CMD_FLASH_DP: u32 = 1 << 21;
pub const CMD_FLASH_RES: u32 = 1 << 20;
pub const CMD_USR: u32 = 1 << 18;

// USER bits.
pub const USR_COMMAND: u32 = 1 << 31;
pub const USR_ADDR: u32 = 1 << 30;
pub const USR_MISO: u32 = 1 << 28;
pub const USR_MOSI: u32 = 1 << 27;

/// `SPI_MEM_MST_ST_END_INT` and `SPI_MEM_SLV_ST_END_INT`: raised when a
/// transaction ends.
const INT_ST_END: u32 = 1 << 3 | 1 << 4;

const RESETS: &[(u32, u32)] = &[
    (0x000, 0x00000000),
    (0x004, 0x00000000),
    (0x008, 0x002ca000),
    (0x00c, 0x00000ffc),
    (0x010, 0x00000021),
    (0x014, 0x00030103),
    (0x018, 0x80000000),
    (0x01c, 0x5c000007),
    (0x020, 0x70000000),
    (0x024, 0x00000000),
    (0x028, 0x00000000),
    (0x02c, 0x00000000),
    (0x034, 0x00000002),
    (0x038, 0xffffffff),
    (0x03c, 0x00000000),
    (0x054, 0x00000200),
    (0x058, 0x00000000),
    (0x05c, 0x00000000),
    (0x060, 0x00000000),
    (0x064, 0x00000000),
    (0x068, 0x00000000),
    (0x06c, 0x00000000),
    (0x070, 0x00000000),
    (0x074, 0x00000000),
    (0x078, 0x00000000),
    (0x07c, 0x00000000),
    (0x080, 0x00000000),
    (0x084, 0x00000000),
    (0x088, 0x00000000),
    (0x08c, 0x00000000),
    (0x090, 0x00000000),
    (0x094, 0x00000000),
    (0x098, 0x00000014),
    (0x09c, 0x08002000),
    (0x0a0, 0x0005757a),
    (0x0a4, 0x00000000),
    (0x0a8, 0x00000001),
    (0x0ac, 0x00000000),
    (0x0b0, 0x00000000),
    (0x0b4, 0x00000000),
    (0x0c0, 0x00000000),
    (0x0c4, 0x00000000),
    (0x0c8, 0x00000000),
    (0x0cc, 0x00000000),
    (0x0dc, 0x00000001),
    (0x0e0, 0x00000000),
    (0x3fc, 0x02007170),
];

const SLOTS: usize = (DATE / 4) as usize + 1;

pub struct SpiMem {
    regs: Vec<u32>,
    present: Vec<bool>,
    /// Whether `CMD` talks to the flash (SPI1) or only stores (SPI0).
    executes: bool,
}

impl SpiMem {
    fn with(executes: bool) -> Self {
        let mut s = SpiMem {
            regs: vec![0; SLOTS],
            present: vec![false; SLOTS],
            executes,
        };
        for &(off, v) in RESETS {
            s.regs[(off / 4) as usize] = v;
            s.present[(off / 4) as usize] = true;
        }
        s
    }

    pub fn spi1() -> Self {
        Self::with(true)
    }

    pub fn spi0() -> Self {
        Self::with(false)
    }

    fn reg(&self, off: u32) -> u32 {
        self.regs[(off / 4) as usize]
    }

    fn set(&mut self, off: u32, v: u32) {
        self.regs[(off / 4) as usize] = v;
    }

    /// Byte `k` of the 64-byte data buffer.
    fn buf_byte(&self, k: usize) -> u8 {
        (self.regs[(W0 / 4) as usize + k / 4] >> (8 * (k % 4))) as u8
    }

    fn set_buf(&mut self, bytes: &[u8]) {
        for (k, b) in bytes.iter().take(64).enumerate() {
            let slot = (W0 / 4) as usize + k / 4;
            let shift = 8 * (k % 4);
            self.regs[slot] = (self.regs[slot] & !(0xFF << shift)) | (*b as u32) << shift;
        }
    }

    pub fn irq(&self) -> bool {
        self.reg(INT_RAW) & self.reg(INT_ENA) != 0
    }

    pub fn read(&self, off: u32) -> Option<u32> {
        if off % 4 != 0 || off > DATE || !self.present[(off / 4) as usize] {
            return None;
        }
        Some(match off {
            INT_ST => self.reg(INT_RAW) & self.reg(INT_ENA),
            INT_CLR => 0,
            _ => self.reg(off),
        })
    }

    pub fn write(&mut self, off: u32, v: u32, chip: &mut FlashChip, flash: &mut [u8]) -> bool {
        if off % 4 != 0 || off > DATE || !self.present[(off / 4) as usize] {
            return false;
        }
        match off {
            CMD if self.executes => {
                self.execute(v, chip, flash);
                self.set(CMD, 0);
            }
            INT_CLR => {
                let raw = self.reg(INT_RAW) & !v;
                self.set(INT_RAW, raw);
            }
            INT_RAW | INT_ST => {}
            _ => self.set(off, v),
        }
        true
    }

    fn execute(&mut self, cmd: u32, chip: &mut FlashChip, flash: &mut [u8]) {
        use flash_chip as f;
        let addr = self.reg(ADDR);
        let addr24 = addr & 0xFF_FFFF;
        if cmd & CMD_USR != 0 {
            self.user_transaction(chip, flash);
        }
        if cmd & CMD_FLASH_WREN != 0 {
            chip.transact(flash, f::CMD_WREN, None, &[], 0);
        }
        if cmd & CMD_FLASH_WRDI != 0 {
            chip.transact(flash, f::CMD_WRDI, None, &[], 0);
        }
        if cmd & CMD_FLASH_RDID != 0 {
            let id = chip.transact(flash, f::CMD_RDID, None, &[], 3);
            self.set_buf(&id);
        }
        if cmd & CMD_FLASH_RDSR != 0 {
            let s = chip.transact(flash, f::CMD_RDSR, None, &[], 1)[0] as u32
                | (chip.transact(flash, f::CMD_RDSR2, None, &[], 1)[0] as u32) << 8;
            let v = (self.reg(RD_STATUS) & !0xFFFF) | s;
            self.set(RD_STATUS, v);
        }
        if cmd & CMD_FLASH_WRSR != 0 {
            let s = self.reg(RD_STATUS);
            chip.transact(flash, f::CMD_WRSR, None, &[s as u8, (s >> 8) as u8], 0);
        }
        if cmd & CMD_FLASH_PP != 0 {
            let len = match addr >> 24 {
                0 => (self.reg(MOSI_DLEN) & 0x3FF) as usize / 8 + 1,
                n => n as usize,
            };
            let data: Vec<u8> = (0..len.min(64)).map(|k| self.buf_byte(k)).collect();
            chip.transact(flash, f::CMD_PP, Some(addr24), &data, 0);
        }
        if cmd & CMD_FLASH_SE != 0 {
            chip.transact(flash, f::CMD_SE, Some(addr24), &[], 0);
        }
        if cmd & CMD_FLASH_BE != 0 {
            chip.transact(flash, f::CMD_BE64, Some(addr24), &[], 0);
        }
        if cmd & CMD_FLASH_CE != 0 {
            chip.transact(flash, f::CMD_CE, None, &[], 0);
        }
        if cmd & CMD_FLASH_DP != 0 {
            chip.transact(flash, f::CMD_DP, None, &[], 0);
        }
        if cmd & CMD_FLASH_RES != 0 {
            chip.transact(flash, f::CMD_RES, None, &[], 1);
        }
        if cmd & CMD_FLASH_READ != 0 {
            let len = ((addr >> 24) as usize).min(64);
            let data = chip.transact(flash, f::CMD_READ, Some(addr24), &[], len);
            self.set_buf(&data);
        }
        let raw = self.reg(INT_RAW) | INT_ST_END;
        self.set(INT_RAW, raw);
    }

    /// `SPI_MEM_USR`: command, optional address, optional MOSI bytes,
    /// optional MISO bytes. Dummy cycles carry no data and are skipped.
    fn user_transaction(&mut self, chip: &mut FlashChip, flash: &mut [u8]) {
        let user = self.reg(USER);
        if user & USR_COMMAND == 0 {
            return;
        }
        let cmd = self.reg(USER2) as u8;
        let addr = if user & USR_ADDR != 0 {
            let bits = ((self.reg(USER1) >> 26) & 0x3F) + 1;
            let a = self.reg(ADDR);
            Some(if bits >= 32 { a } else { a & ((1 << bits) - 1) })
        } else {
            None
        };
        let mosi: Vec<u8> = if user & USR_MOSI != 0 {
            let bytes = ((self.reg(MOSI_DLEN) & 0x3FF) as usize + 1).div_ceil(8);
            (0..bytes.min(64)).map(|k| self.buf_byte(k)).collect()
        } else {
            Vec::new()
        };
        let miso_len = if user & USR_MISO != 0 {
            ((self.reg(MISO_DLEN) & 0x3FF) as usize + 1)
                .div_ceil(8)
                .min(64)
        } else {
            0
        };
        let reply = chip.transact(flash, cmd, addr, &mosi, miso_len);
        if miso_len > 0 {
            self.set_buf(&reply);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::esp32c3::flash_chip::{JEDEC_ID, SR_WEL};

    struct Rig {
        spi: SpiMem,
        chip: FlashChip,
        flash: Vec<u8>,
    }

    impl Rig {
        fn new() -> Self {
            Rig {
                spi: SpiMem::spi1(),
                chip: FlashChip::default(),
                flash: vec![0xFF; 0x10_0000],
            }
        }
        fn w(&mut self, off: u32, v: u32) {
            assert!(self.spi.write(off, v, &mut self.chip, &mut self.flash));
        }
        fn r(&self, off: u32) -> u32 {
            self.spi.read(off).unwrap()
        }
        /// What `bootloader_flash_execute_command_common` programs.
        fn user(
            &mut self,
            cmd: u8,
            addr_bits: u32,
            addr: u32,
            mosi_bits: u32,
            mosi: u32,
            miso_bits: u32,
        ) -> u32 {
            let mut user = USR_COMMAND;
            if addr_bits > 0 {
                user |= USR_ADDR;
            }
            if miso_bits > 0 {
                user |= USR_MISO;
            }
            if mosi_bits > 0 {
                user |= USR_MOSI;
            }
            self.w(USER, user);
            self.w(USER2, 7 << 28 | cmd as u32);
            self.w(ADDR, addr);
            self.w(USER1, (addr_bits.max(1) - 1) << 26);
            self.w(MISO_DLEN, miso_bits.max(1) - 1);
            self.w(MOSI_DLEN, mosi_bits.max(1) - 1);
            self.w(W0, mosi);
            self.w(CMD, CMD_USR);
            assert_eq!(self.r(CMD), 0, "done at once");
            let v = self.r(W0);
            if miso_bits < 32 {
                v & !(u32::MAX << miso_bits)
            } else {
                v
            }
        }
    }

    #[test]
    fn user_rdid_puts_the_id_bytes_in_order_in_w0() {
        let mut rig = Rig::new();
        let id = rig.user(0x9F, 0, 0, 0, 0, 24);
        assert_eq!(
            id,
            u32::from_le_bytes([JEDEC_ID[0], JEDEC_ID[1], JEDEC_ID[2], 0])
        );
        // bootloader_read_flash_id swaps it into mfr << 16 | type << 8 | cap.
        let dev = ((id & 0xFF) << 16) | ((id >> 16) & 0xFF) | (id & 0xFF00);
        assert_eq!(dev, 0x20_4016);
    }

    #[test]
    fn a_user_read_takes_its_address_from_the_low_bits() {
        let mut rig = Rig::new();
        rig.flash[0x1234..0x1238].copy_from_slice(&[1, 2, 3, 4]);
        let v = rig.user(0x0B, 24, 0xAB00_1234, 0, 0, 32);
        assert_eq!(v, 0x0403_0201);
    }

    #[test]
    fn built_in_erase_and_program_follow_write_enable() {
        let mut rig = Rig::new();
        rig.flash[0x2000..0x3000].fill(0);
        rig.w(ADDR, 0x2345);
        rig.w(CMD, CMD_FLASH_SE);
        assert_eq!(rig.flash[0x2000], 0, "no write enable");
        rig.w(CMD, CMD_FLASH_WREN);
        rig.w(CMD, CMD_FLASH_RDSR);
        assert_eq!(rig.r(RD_STATUS) & SR_WEL, SR_WEL);
        rig.w(CMD, CMD_FLASH_SE);
        assert!(rig.flash[0x2000..0x3000].iter().all(|&b| b == 0xFF));
        // Page program: address in the low 24 bits, length in the top byte.
        rig.w(W0, 0x4433_2211);
        rig.w(W1, 0x55);
        rig.w(ADDR, 5 << 24 | 0x2100);
        rig.w(CMD, CMD_FLASH_WREN);
        rig.w(CMD, CMD_FLASH_PP);
        assert_eq!(
            &rig.flash[0x2100..0x2106],
            &[0x11, 0x22, 0x33, 0x44, 0x55, 0xFF]
        );
        assert_ne!(rig.r(INT_RAW) & INT_ST_END, 0);
    }
    const W1: u32 = 0x05C;

    #[test]
    fn user_write_status_sets_qe_through_two_bytes() {
        let mut rig = Rig::new();
        rig.user(0x06, 0, 0, 0, 0, 0);
        rig.user(0x01, 0, 0, 16, 0x0200, 0);
        assert_eq!(rig.user(0x35, 0, 0, 0, 0, 8), 0x02);
    }

    #[test]
    fn spi0_only_stores() {
        let mut spi0 = SpiMem::spi0();
        let mut chip = FlashChip::default();
        let mut flash = vec![0xFF; 16];
        spi0.write(CMD, CMD_FLASH_WREN, &mut chip, &mut flash);
        assert_eq!(chip.status() & SR_WEL, 0);
        assert_eq!(spi0.read(CMD), Some(CMD_FLASH_WREN));
    }
}

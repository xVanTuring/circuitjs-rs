// SPDX-License-Identifier: GPL-2.0-or-later
//! The eFuse controller, with the fuses a factory-programmed module carries.
//!
//! Layout and reset values are from `soc/esp32c3/register/soc/efuse_reg.h`.
//! The fuses never change: a programming command completes and burns
//! nothing, as if every bit were write-protected.
//!
//! What is burnt (everything else reads 0):
//! * The MAC address 02:C3:00:00:00:01 — locally administered, so it cannot
//!   be mistaken for a real device's. `esp_efuse_mac_get_default` reads the
//!   48 bits of `MAC_1:MAC_0` most significant byte first.
//! * Chip revision v0.4 (`WAFER_VERSION_MINOR_LO` = 4), package 0, 4 MiB
//!   of flash in the package (`FLASH_CAP` = 1), system data block version
//!   1.1.
//! * ADC calibration, block version 1 as `esp_efuse_rtc_calib.c` reads it:
//!   for each attenuation, the reading `digi` the ADC gave at a reference
//!   voltage of 400, 550, 750 or 1370 mV, stored as `digi - 2000` in sign
//!   and magnitude (bit 9 is the sign). The readings lie on the model ADC's
//!   straight line ([`super::saradc`]), so ESP-IDF's first-step line —
//!   millivolts = raw × reference ÷ `digi` — is the model's line, and its
//!   second step takes out the model's bend. The initial codes are 0.

pub const BASE: u32 = 0x6000_8800;

const MAC_0: u32 = 0x044;
const MAC_1: u32 = 0x048;
const SYS_3: u32 = 0x050;
const SYS_PART1_DATA4: u32 = 0x06C;
const CMD: u32 = 0x1D4;
const INT_RAW: u32 = 0x1D8;
const INT_ST: u32 = 0x1DC;
const INT_ENA: u32 = 0x1E0;
const INT_CLR: u32 = 0x1E4;
const DATE: u32 = 0x1FC;

const READ_CMD: u32 = 1 << 0;
const PGM_CMD: u32 = 1 << 1;

/// The ADC readings at the calibration voltages, attenuation 0..3.
pub const CAL_DIGI: [u32; 4] = [2184, 2145, 2363, 2244];
/// The calibration voltages ESP-IDF pairs with those readings, in mV.
pub const CAL_MV: [u32; 4] = [400, 550, 750, 1370];

/// Registers software may write and read back: the programming buffer,
/// clock and timing configuration, the op code, interrupt enables.
const WRITABLE: &[u32] = &[
    0x000, 0x004, 0x008, 0x00C, 0x010, 0x014, 0x018, 0x01C, 0x020, 0x024, 0x028, 0x1C8, 0x1CC,
    INT_ENA, 0x1E8, 0x1EC, 0x1F0, 0x1F4,
];

/// Reset values that are not zero (`efuse_reg.h`).
const RESETS: &[(u32, u32)] = &[
    (0x1C8, 0x0000_0002),
    (0x1E8, 0x0001_FE1C),
    (0x1EC, 0x1200_0000),
    (0x1F0, 0x0028_8000),
    (0x1F4, 0x0000_0190),
    (DATE, 0x0200_7200),
];

const SLOTS: usize = (DATE / 4) as usize + 1;

pub struct Efuse {
    regs: [u32; SLOTS],
}

/// A 10-bit calibration voltage field: `digi - 2000` in sign and magnitude.
fn cal_vol_field(digi: u32) -> u32 {
    if digi >= 2000 {
        digi - 2000
    } else {
        0x200 | (2000 - digi)
    }
}

/// Put `value` at bit `bit` of block 2 (`RD_SYS_PART1_DATA0` is bit 0),
/// across a register boundary if need be.
fn put_block2(regs: &mut [u32; SLOTS], bit: u32, width: u32, value: u32) {
    for k in 0..width {
        let at = bit + k;
        let slot = ((0x05C + 4 * (at / 32)) / 4) as usize;
        if value >> k & 1 != 0 {
            regs[slot] |= 1 << (at % 32);
        }
    }
}

impl Default for Efuse {
    fn default() -> Self {
        let mut regs = [0u32; SLOTS];
        for &(off, v) in RESETS {
            regs[(off / 4) as usize] = v;
        }
        regs[(MAC_0 / 4) as usize] = 0x0000_0001;
        regs[(MAC_1 / 4) as usize] = 0x02C3;
        // WAFER_VERSION_MINOR_LO [20:18] = 4, BLK_VERSION_MINOR [26:24] = 1,
        // FLASH_CAP [29:27] = 1.
        regs[(SYS_3 / 4) as usize] = 4 << 18 | 1 << 24 | 1 << 27;
        // BLK_VERSION_MAJOR, bits 1:0 of RD_SYS_PART1_DATA4.
        regs[(SYS_PART1_DATA4 / 4) as usize] = 1;
        // ADC1_CAL_VOL_ATTEN0..3 start at block-2 bits 188, 198, 208, 218
        // (the field descriptors in `esp_efuse_table.c`).
        for (i, digi) in CAL_DIGI.iter().enumerate() {
            put_block2(&mut regs, 188 + 10 * i as u32, 10, cal_vol_field(*digi));
        }
        Efuse { regs }
    }
}

impl Efuse {
    pub fn read(&self, off: u32) -> Option<u32> {
        if off % 4 != 0 || off > DATE {
            return None;
        }
        Some(match off {
            INT_ST => self.regs[(INT_RAW / 4) as usize] & self.regs[(INT_ENA / 4) as usize],
            INT_CLR => 0,
            _ => self.regs[(off / 4) as usize],
        })
    }

    pub fn write(&mut self, off: u32, v: u32) -> bool {
        if off % 4 != 0 || off > DATE {
            return false;
        }
        let raw = (INT_RAW / 4) as usize;
        match off {
            CMD => {
                // Both commands finish at once; the block number is kept.
                if v & READ_CMD != 0 {
                    self.regs[raw] |= 1;
                }
                if v & PGM_CMD != 0 {
                    self.regs[raw] |= 2;
                }
                self.regs[(CMD / 4) as usize] = v & !(READ_CMD | PGM_CMD);
            }
            INT_CLR => self.regs[raw] &= !v,
            _ if WRITABLE.contains(&off) => self.regs[(off / 4) as usize] = v,
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `bits` bits of block 2 from bit `bit`, as `esp_efuse_read_field_blob`
    /// assembles them.
    fn field(e: &Efuse, bit: u32, bits: u32) -> u32 {
        (0..bits).fold(0, |acc, k| {
            let at = bit + k;
            let reg = e.read(0x05C + 4 * (at / 32)).unwrap();
            acc | (reg >> (at % 32) & 1) << k
        })
    }

    #[test]
    fn calibration_fields_decode_as_esp_idf_reads_them() {
        let e = Efuse::default();
        assert_eq!(field(&e, 128, 2), 1, "BLK_VERSION_MAJOR");
        for (i, (digi, mv)) in CAL_DIGI.iter().zip(CAL_MV).enumerate() {
            let v = field(&e, 188 + 10 * i as u32, 10);
            let decoded = if v & 0x200 != 0 {
                2000 - (v & !0x200)
            } else {
                2000 + v
            };
            assert_eq!(decoded, *digi);
            // The calibration point lies on the model ADC's straight line,
            // the line ESP-IDF's first step draws through it; the bend off
            // that line is what its second step takes out again.
            let fs = super::super::saradc::FULL_SCALE_MV[i];
            let on_line = (i64::from(mv) * 4095 * 2 + fs) / (2 * fs);
            assert!(
                on_line.abs_diff(i64::from(*digi)) <= 1,
                "atten {i}: {on_line} vs {digi}"
            );
        }
        // A split field: ATTEN0 is bits 31:28 of DATA5 and 5:0 of DATA6.
        assert_eq!(e.read(0x074).unwrap() & 0x3F, 184 >> 4);
        // ATTEN3 is bits 31:26 of DATA6 and 3:0 of DATA7.
        assert_eq!(e.read(0x078).unwrap() & 0xF, 244 >> 6);
        assert_eq!(cal_vol_field(1990), 0x200 | 10);
    }

    #[test]
    fn commands_finish_at_once_and_fuses_do_not_change() {
        let mut e = Efuse::default();
        let mac = e.read(MAC_0);
        e.write(0x000, 0xFFFF_FFFF);
        e.write(CMD, PGM_CMD | 2 << 2);
        assert_eq!(e.read(CMD), Some(2 << 2));
        assert_eq!(e.read(INT_RAW), Some(2));
        e.write(CMD, READ_CMD);
        assert_eq!(e.read(INT_RAW), Some(3));
        e.write(INT_CLR, 1);
        assert_eq!(e.read(INT_RAW), Some(2));
        assert_eq!(e.read(MAC_0), mac);
        e.write(MAC_0, 0);
        assert_eq!(e.read(MAC_0), mac, "read-only");
        assert_eq!(e.read(0x000), Some(0xFFFF_FFFF));
    }
}

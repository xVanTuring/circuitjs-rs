// SPDX-License-Identifier: GPL-2.0-or-later
//! The firmware a board carries: turning what a user uploads into a flash
//! image, and packing that image for the circuit file.
//!
//! `arduino-cli compile` leaves two files a user might pick: the whole flash
//! (`<sketch>.ino.merged.bin`, bootloader at 0, partition table at 0x8000,
//! application at 0x10000, padded to the flash size) and the application
//! alone (`<sketch>.ino.bin`). A merged image is taken as it is. An
//! application alone is placed at 0x10000 behind the partition table of the
//! board's default partition scheme — "Default 4MB with spiffs" — rebuilt
//! here row for row, with the MD5 row `gen_esp32part.py` appends
//! (`esp_flash_partitions.h`: magic 0xEBEB, fourteen 0xFF bytes, then the MD5
//! of every row before it).
//!
//! Most of a 4 MiB flash is erased, so the circuit file carries only the
//! 4 KiB sectors that hold something: a four-byte tag `C3FL`, the flash size,
//! then runs of `offset, length, bytes` (little-endian `u32`s).

use super::image::{self, ImageError, PARTITION_TABLE_OFFSET};
use super::md5;
#[cfg(test)]
use super::DEFAULT_FLASH_SIZE;
use super::ERASED;

/// Where the application goes (`CONFIG_PARTITION_TABLE_OFFSET` + 0x8000, the
/// first partition slot esptool writes an app to).
pub const APP_OFFSET: usize = 0x1_0000;
/// A flash sector: the unit the packed form keeps or leaves out.
pub const SECTOR: usize = 0x1000;
/// The packed form's tag.
pub const PACK_TAG: &[u8; 4] = b"C3FL";

/// One row of a partition table: type, subtype, offset, size, label.
type Row = (u8, u8, u32, u32, &'static str);

/// arduino-esp32's `tools/partitions/default.csv`.
pub const DEFAULT_PARTITIONS: [Row; 6] = [
    (0x01, 0x02, 0x9000, 0x5000, "nvs"),
    (0x01, 0x00, 0xE000, 0x2000, "otadata"),
    (0x00, 0x10, 0x1_0000, 0x14_0000, "app0"),
    (0x00, 0x11, 0x15_0000, 0x14_0000, "app1"),
    (0x01, 0x82, 0x29_0000, 0x16_0000, "spiffs"),
    (0x01, 0x03, 0x3F_0000, 0x1_0000, "coredump"),
];

/// A partition table as `gen_esp32part.py` writes it, MD5 row included,
/// padded with erased bytes to its 0xC00-byte slot.
pub fn partition_table(rows: &[Row]) -> Vec<u8> {
    let mut t = Vec::with_capacity(image::PARTITION_TABLE_MAX_LEN);
    for &(kind, subtype, offset, size, label) in rows {
        t.extend_from_slice(&image::PARTITION_MAGIC.to_le_bytes());
        t.push(kind);
        t.push(subtype);
        t.extend_from_slice(&offset.to_le_bytes());
        t.extend_from_slice(&size.to_le_bytes());
        let mut name = [0u8; 16];
        let n = label.len().min(16);
        name[..n].copy_from_slice(&label.as_bytes()[..n]);
        t.extend_from_slice(&name);
        t.extend_from_slice(&0u32.to_le_bytes());
    }
    let digest = md5::digest(&t);
    t.extend_from_slice(&image::PARTITION_MAGIC_MD5.to_le_bytes());
    t.extend_from_slice(&[0xFF; 14]);
    t.extend_from_slice(&digest);
    t.resize(image::PARTITION_TABLE_MAX_LEN, ERASED);
    t
}

/// The flash image an uploaded file stands for: a merged image as it is, an
/// application image behind the default partition table.
pub fn flash_from_upload(bytes: &[u8]) -> Result<Vec<u8>, ImageError> {
    if let Ok(parts) = image::parse_partition_table(bytes) {
        let app = image::boot_partition(&parts)?;
        let at = app.offset as usize;
        image::parse_app_image(bytes.get(at..).ok_or(ImageError::Truncated)?)?;
        return Ok(bytes.to_vec());
    }
    let app = image::parse_app_image(bytes)?;
    let mut flash = vec![ERASED; APP_OFFSET + app.len.max(bytes.len())];
    let table = partition_table(&DEFAULT_PARTITIONS);
    flash[PARTITION_TABLE_OFFSET..PARTITION_TABLE_OFFSET + table.len()].copy_from_slice(&table);
    flash[APP_OFFSET..APP_OFFSET + bytes.len()].copy_from_slice(bytes);
    Ok(flash)
}

/// Pack a flash image: every run of sectors that are not all erased.
pub fn pack(flash: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(PACK_TAG);
    out.extend_from_slice(&(flash.len() as u32).to_le_bytes());
    let used = |s: usize| {
        let end = (s + SECTOR).min(flash.len());
        flash[s..end].iter().any(|&b| b != ERASED)
    };
    let mut s = 0;
    while s < flash.len() {
        if !used(s) {
            s += SECTOR;
            continue;
        }
        let start = s;
        while s < flash.len() && used(s) {
            s += SECTOR;
        }
        let end = s.min(flash.len());
        out.extend_from_slice(&(start as u32).to_le_bytes());
        out.extend_from_slice(&((end - start) as u32).to_le_bytes());
        out.extend_from_slice(&flash[start..end]);
    }
    out
}

/// Unpack what [`pack`] wrote; `None` for anything malformed.
pub fn unpack(packed: &[u8]) -> Option<Vec<u8>> {
    let word = |at: usize| -> Option<usize> {
        let b = packed.get(at..at + 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    if packed.get(..4)? != PACK_TAG {
        return None;
    }
    let size = word(4)?;
    // Refuse sizes a real part never has, so a damaged file cannot ask for
    // gigabytes.
    if size > 16 << 20 {
        return None;
    }
    let mut flash = vec![ERASED; size];
    let mut at = 8;
    while at < packed.len() {
        let offset = word(at)?;
        let len = word(at + 4)?;
        let data = packed.get(at + 8..at + 8 + len)?;
        flash.get_mut(offset..offset + len)?.copy_from_slice(data);
        at += 8 + len;
    }
    Some(flash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::esp32c3::image::testimage::build;

    #[test]
    fn the_default_table_matches_what_arduino_cli_writes() {
        // The first 0x100 bytes of the partitions.bin a default build of an
        // ESP32-C3 sketch leaves next to the sketch: six rows, then the MD5
        // row, whose digest arduino-cli computed as 972dae2f...24c0666b.
        let t = partition_table(&DEFAULT_PARTITIONS);
        assert_eq!(t.len(), 0xC00);
        let parts = image::parse_partition_table(&{
            let mut f = vec![ERASED; 0x9000];
            f[0x8000..0x8C00].copy_from_slice(&t);
            f
        })
        .unwrap();
        assert_eq!(parts.len(), 6);
        assert_eq!(parts[2].label, "app0");
        assert_eq!(&t[6 * 32..6 * 32 + 2], &[0xEB, 0xEB]);
        assert_eq!(
            &t[6 * 32 + 16..6 * 32 + 32],
            &[
                0x97, 0x2d, 0xae, 0x2f, 0xf8, 0x72, 0xa0, 0x14, 0x2d, 0x60, 0xba, 0xd1, 0x24, 0xc0,
                0x66, 0x6b
            ]
        );
        assert!(t[7 * 32..].iter().all(|&b| b == ERASED));
    }

    #[test]
    fn an_application_alone_lands_behind_the_default_table() {
        let app = build(0x4200_0020, &[(0x4200_0020, &[1, 2, 3, 4])]);
        let flash = flash_from_upload(&app).unwrap();
        assert_eq!(&flash[APP_OFFSET..APP_OFFSET + app.len()], &app[..]);
        let parts = image::parse_partition_table(&flash).unwrap();
        assert_eq!(image::boot_partition(&parts).unwrap().offset, 0x1_0000);
    }

    #[test]
    fn a_merged_image_is_taken_as_it_is() {
        let app = build(0x4200_0020, &[(0x4200_0020, &[1, 2, 3, 4])]);
        let mut merged = flash_from_upload(&app).unwrap();
        // Something at offset 0, as the bootloader would be.
        merged[..app.len()].copy_from_slice(&app);
        assert_eq!(flash_from_upload(&merged).unwrap(), merged);
    }

    #[test]
    fn garbage_is_refused() {
        assert!(flash_from_upload(b"not firmware").is_err());
        assert!(flash_from_upload(&[]).is_err());
    }

    #[test]
    fn packing_keeps_only_used_sectors_and_round_trips() {
        let mut flash = vec![ERASED; DEFAULT_FLASH_SIZE];
        flash[0x8000] = 1;
        flash[0x1_0FFF] = 2;
        flash[0x1_1000] = 3;
        flash[0x3F_FFFF] = 4;
        let packed = pack(&flash);
        // Tag and size, then three runs: 0x8000 (one sector), 0x10000 (two
        // adjacent sectors), 0x3FF000 (one).
        assert_eq!(packed.len(), 8 + 3 * 8 + 4 * SECTOR);
        assert_eq!(unpack(&packed).unwrap(), flash);
    }

    #[test]
    fn a_damaged_pack_is_refused() {
        let mut flash = vec![ERASED; DEFAULT_FLASH_SIZE];
        flash[5] = 0;
        let packed = pack(&flash);
        assert!(
            unpack(&packed[..packed.len() - 1]).is_none(),
            "truncated run"
        );
        assert!(unpack(b"XXXX\0\0\0\0").is_none(), "wrong tag");
        let mut huge = packed.clone();
        huge[4..8].copy_from_slice(&(1u32 << 30).to_le_bytes());
        assert!(unpack(&huge).is_none(), "absurd size");
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! The ESP application image and the partition table, as they sit in flash.
//!
//! Layouts are from ESP-IDF: `esp_app_format.h` (`esp_image_header_t`,
//! `esp_image_segment_header_t`, the checksum rule) and
//! `esp_flash_partitions.h` (`esp_partition_info_t`). The simulator boots the
//! application directly, doing what the second-stage bootloader would have
//! done with these structures, so it needs to read both.

/// `ESP_IMAGE_HEADER_MAGIC`.
pub const IMAGE_MAGIC: u8 = 0xE9;
/// `esp_image_header_t` is 24 bytes, `esp_image_segment_header_t` 8.
pub const IMAGE_HEADER_LEN: usize = 24;
pub const SEGMENT_HEADER_LEN: usize = 8;
/// The checksum is seeded with `ESP_ROM_CHECKSUM_INITIAL`.
pub const CHECKSUM_SEED: u8 = 0xEF;
/// `ESP_IMAGE_MAX_SEGMENTS`.
pub const MAX_SEGMENTS: usize = 16;
/// `esp_chip_id_t` for the ESP32-C3.
pub const CHIP_ID_ESP32C3: u16 = 0x0005;

/// `ESP_PARTITION_TABLE_OFFSET`: where the bootloader looks by default.
pub const PARTITION_TABLE_OFFSET: usize = 0x8000;
/// `ESP_PARTITION_TABLE_MAX_LEN`.
pub const PARTITION_TABLE_MAX_LEN: usize = 0xC00;
/// `ESP_PARTITION_MAGIC` and `ESP_PARTITION_MAGIC_MD5`, as little-endian
/// `u16`s.
pub const PARTITION_MAGIC: u16 = 0x50AA;
pub const PARTITION_MAGIC_MD5: u16 = 0xEBEB;
pub const PARTITION_ENTRY_LEN: usize = 32;
/// `PART_TYPE_APP`, and the factory and first OTA subtypes.
pub const PART_TYPE_APP: u8 = 0x00;
pub const PART_SUBTYPE_FACTORY: u8 = 0x00;
pub const PART_SUBTYPE_OTA_0: u8 = 0x10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// Fewer bytes than the structure being read.
    Truncated,
    BadMagic(u8),
    TooManySegments(usize),
    /// The stored checksum and the one computed over the segment data.
    Checksum {
        stored: u8,
        computed: u8,
    },
    WrongChip(u16),
    NoPartitionTable,
    NoAppPartition,
}

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageError::Truncated => write!(f, "image is truncated"),
            ImageError::BadMagic(m) => write!(f, "not an ESP image (magic {m:#04x})"),
            ImageError::TooManySegments(n) => write!(f, "{n} segments (at most 16)"),
            ImageError::Checksum { stored, computed } => {
                write!(f, "checksum {stored:#04x}, computed {computed:#04x}")
            }
            ImageError::WrongChip(id) => write!(f, "image is for chip id {id}, not the ESP32-C3"),
            ImageError::NoPartitionTable => write!(f, "no partition table at 0x8000"),
            ImageError::NoAppPartition => write!(f, "partition table has no app partition"),
        }
    }
}

/// One loadable segment: where it goes and where its bytes are, as an offset
/// from the start of the image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub load_addr: u32,
    pub data_offset: usize,
    pub len: usize,
}

/// The parts of an image header the loader uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppImage {
    pub entry: u32,
    pub chip_id: u16,
    /// `spi_size` nibble: 0 = 1 MB, 1 = 2 MB, 2 = 4 MB, 3 = 8 MB, 4 = 16 MB.
    pub flash_size_code: u8,
    pub segments: Vec<Segment>,
    /// Image length through the checksum byte (and the SHA-256 digest, when
    /// one is appended).
    pub len: usize,
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, ImageError> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or(ImageError::Truncated)
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, ImageError> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or(ImageError::Truncated)
}

/// Parse and checksum the application image at the start of `b`.
pub fn parse_app_image(b: &[u8]) -> Result<AppImage, ImageError> {
    let header = b.get(..IMAGE_HEADER_LEN).ok_or(ImageError::Truncated)?;
    if header[0] != IMAGE_MAGIC {
        return Err(ImageError::BadMagic(header[0]));
    }
    let count = header[1] as usize;
    if count > MAX_SEGMENTS {
        return Err(ImageError::TooManySegments(count));
    }
    let chip_id = u16_at(b, 12)?;
    if chip_id != CHIP_ID_ESP32C3 {
        return Err(ImageError::WrongChip(chip_id));
    }
    let mut segments = Vec::with_capacity(count);
    let mut at = IMAGE_HEADER_LEN;
    let mut checksum = CHECKSUM_SEED;
    for _ in 0..count {
        let load_addr = u32_at(b, at)?;
        let len = u32_at(b, at + 4)? as usize;
        let data_offset = at + SEGMENT_HEADER_LEN;
        let data = b
            .get(data_offset..data_offset + len)
            .ok_or(ImageError::Truncated)?;
        checksum = data.iter().fold(checksum, |c, &x| c ^ x);
        segments.push(Segment {
            load_addr,
            data_offset,
            len,
        });
        at = data_offset + len;
    }
    // Zero padding so that the checksum byte ends a 16-byte block.
    let checksum_at = at | 15;
    let stored = *b.get(checksum_at).ok_or(ImageError::Truncated)?;
    if stored != checksum {
        return Err(ImageError::Checksum {
            stored,
            computed: checksum,
        });
    }
    let hash_appended = header[23] == 1;
    let len = checksum_at + 1 + if hash_appended { 32 } else { 0 };
    Ok(AppImage {
        entry: u32_at(b, 4)?,
        chip_id,
        flash_size_code: header[3] >> 4,
        segments,
        len,
    })
}

/// One row of the partition table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partition {
    pub kind: u8,
    pub subtype: u8,
    pub offset: u32,
    pub size: u32,
    pub label: String,
}

/// The partition table at [`PARTITION_TABLE_OFFSET`] of a flash image, up to
/// its end marker or MD5 row.
pub fn parse_partition_table(flash: &[u8]) -> Result<Vec<Partition>, ImageError> {
    let table = flash
        .get(PARTITION_TABLE_OFFSET..)
        .ok_or(ImageError::NoPartitionTable)?;
    let mut rows = Vec::new();
    for entry in table
        .chunks_exact(PARTITION_ENTRY_LEN)
        .take(PARTITION_TABLE_MAX_LEN / PARTITION_ENTRY_LEN)
    {
        if u16_at(entry, 0)? != PARTITION_MAGIC {
            break;
        }
        let label = &entry[12..28];
        let end = label.iter().position(|&c| c == 0).unwrap_or(label.len());
        rows.push(Partition {
            kind: entry[2],
            subtype: entry[3],
            offset: u32_at(entry, 4)?,
            size: u32_at(entry, 8)?,
            label: String::from_utf8_lossy(&label[..end]).into_owned(),
        });
    }
    if rows.is_empty() {
        return Err(ImageError::NoPartitionTable);
    }
    Ok(rows)
}

/// The partition the bootloader would start with no OTA data: the factory
/// app if there is one, otherwise the first OTA slot.
pub fn boot_partition(parts: &[Partition]) -> Result<&Partition, ImageError> {
    let app = |sub: u8| {
        parts
            .iter()
            .find(|p| p.kind == PART_TYPE_APP && p.subtype == sub)
    };
    app(PART_SUBTYPE_FACTORY)
        .or_else(|| app(PART_SUBTYPE_OTA_0))
        .ok_or(ImageError::NoAppPartition)
}

#[cfg(test)]
pub(crate) mod testimage {
    use super::*;

    /// Build an image the way esptool lays one out: header, segments, zero
    /// padding, checksum byte.
    pub fn build(entry: u32, segments: &[(u32, &[u8])]) -> Vec<u8> {
        let mut b = vec![0u8; IMAGE_HEADER_LEN];
        b[0] = IMAGE_MAGIC;
        b[1] = segments.len() as u8;
        b[2] = 2; // DIO
        b[3] = 0x20; // 4 MB, 80 MHz nibble 0
        b[4..8].copy_from_slice(&entry.to_le_bytes());
        b[12..14].copy_from_slice(&CHIP_ID_ESP32C3.to_le_bytes());
        let mut sum = CHECKSUM_SEED;
        for (addr, data) in segments {
            b.extend_from_slice(&addr.to_le_bytes());
            b.extend_from_slice(&(data.len() as u32).to_le_bytes());
            b.extend_from_slice(data);
            sum = data.iter().fold(sum, |c, &x| c ^ x);
        }
        while b.len() % 16 != 15 {
            b.push(0);
        }
        b.push(sum);
        b
    }

    /// One partition table row.
    pub fn row(kind: u8, subtype: u8, offset: u32, size: u32, label: &str) -> Vec<u8> {
        let mut r = Vec::with_capacity(PARTITION_ENTRY_LEN);
        r.extend_from_slice(&PARTITION_MAGIC.to_le_bytes());
        r.push(kind);
        r.push(subtype);
        r.extend_from_slice(&offset.to_le_bytes());
        r.extend_from_slice(&size.to_le_bytes());
        let mut name = [0u8; 16];
        name[..label.len()].copy_from_slice(label.as_bytes());
        r.extend_from_slice(&name);
        r.extend_from_slice(&0u32.to_le_bytes());
        r
    }
}

#[cfg(test)]
mod tests {
    use super::testimage::*;
    use super::*;

    #[test]
    fn segments_and_entry_come_out_of_a_well_formed_image() {
        let img = build(
            0x4038_0080,
            &[(0x3C00_0020, &[1, 2, 3]), (0x4038_0000, &[4, 5, 6, 7, 8])],
        );
        let app = parse_app_image(&img).unwrap();
        assert_eq!(app.entry, 0x4038_0080);
        assert_eq!(app.flash_size_code, 2);
        assert_eq!(
            app.segments,
            vec![
                Segment {
                    load_addr: 0x3C00_0020,
                    data_offset: 32,
                    len: 3
                },
                Segment {
                    load_addr: 0x4038_0000,
                    data_offset: 43,
                    len: 5
                },
            ]
        );
        // 24 + 8 + 3 + 8 + 5 = 48 bytes of content: the checksum is padded
        // out to the end of the next block, byte 63.
        assert_eq!(app.len, 64);
        // 0xEF ^ 1 ^ 2 ^ 3 ^ 4 ^ 5 ^ 6 ^ 7 ^ 8 = 0xEF ^ 8 = 0xE7.
        assert_eq!(img[63], 0xE7);
    }

    #[test]
    fn content_ending_one_short_of_a_block_puts_the_checksum_right_after_it() {
        // 24 + 8 + 15 = 47: the checksum is byte 47, with no padding.
        let img = build(0, &[(0x3FC8_0000, &[0; 15])]);
        assert_eq!(img.len(), 48);
        assert_eq!(parse_app_image(&img).unwrap().len, 48);
    }

    #[test]
    fn an_appended_hash_extends_the_image() {
        let mut img = build(0, &[(0x3FC8_0000, &[9])]);
        img[23] = 1;
        img.extend_from_slice(&[0xAA; 32]);
        assert_eq!(parse_app_image(&img).unwrap().len, img.len());
    }

    #[test]
    fn damaged_images_are_refused() {
        let img = build(0, &[(0x3FC8_0000, &[1, 2, 3])]);
        let mut bad = img.clone();
        bad[0] = 0xE8;
        assert_eq!(parse_app_image(&bad), Err(ImageError::BadMagic(0xE8)));
        let mut bad = img.clone();
        bad[33] ^= 0x40;
        assert_eq!(
            parse_app_image(&bad),
            Err(ImageError::Checksum {
                stored: 0xEF,
                computed: 0xAF
            })
        );
        assert_eq!(
            parse_app_image(&img[..img.len() - 1]),
            Err(ImageError::Truncated)
        );
        let mut bad = img.clone();
        bad[12] = 0; // chip id 0: the original ESP32
        assert_eq!(parse_app_image(&bad), Err(ImageError::WrongChip(0)));
    }

    #[test]
    fn the_partition_table_stops_at_its_md5_row_and_the_factory_app_boots() {
        let mut flash = vec![0xFFu8; 0x9000];
        let mut table = Vec::new();
        table.extend(row(0x01, 0x02, 0x9000, 0x5000, "nvs"));
        table.extend(row(0x01, 0x00, 0xE000, 0x2000, "otadata"));
        table.extend(row(0x00, 0x10, 0x10000, 0x14_0000, "app0"));
        table.extend(row(0x00, 0x00, 0x15_0000, 0x14_0000, "factory"));
        table.extend_from_slice(&PARTITION_MAGIC_MD5.to_le_bytes());
        table.extend_from_slice(&[0xFF; 30]);
        flash[0x8000..0x8000 + table.len()].copy_from_slice(&table);
        let parts = parse_partition_table(&flash).unwrap();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0].label, "nvs");
        assert_eq!(parts[2].offset, 0x10000);
        assert_eq!(boot_partition(&parts).unwrap().label, "factory");
        assert_eq!(boot_partition(&parts[..3]).unwrap().label, "app0");
        assert_eq!(boot_partition(&parts[..2]), Err(ImageError::NoAppPartition));
    }

    #[test]
    fn erased_flash_has_no_partition_table() {
        assert_eq!(
            parse_partition_table(&vec![0xFF; 0x9000]),
            Err(ImageError::NoPartitionTable)
        );
        assert_eq!(
            parse_partition_table(&[0; 16]),
            Err(ImageError::NoPartitionTable)
        );
    }
}

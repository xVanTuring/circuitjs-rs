// SPDX-License-Identifier: GPL-2.0-or-later
//! UF2, the file a Pico is flashed with, and the flash image it stands for.
//!
//! Source: the UF2 specification (github.com/microsoft/uf2, `README.md`):
//! 512-byte blocks, each with two start magics, flags, a target address, a
//! payload of up to 476 bytes, block number and count, a family ID (when
//! flag 0x2000 is set), and an end magic. The RP2040's family ID is
//! 0xE48BFF56 (`picotool`'s `uf2.h`, `RP2040_FAMILY_ID`).
//!
//! `arduino-cli` also leaves `<sketch>.ino.bin`, the raw flash contents from
//! offset 0; [`flash_from_upload`] takes either.

/// A block's first, second and last word.
pub const MAGIC_START0: u32 = 0x0A32_4655;
pub const MAGIC_START1: u32 = 0x9E5D_5157;
pub const MAGIC_END: u32 = 0x0AB1_6F30;
/// Flags: the block is not meant for main flash; the family ID field is set.
pub const FLAG_NOT_MAIN_FLASH: u32 = 0x0000_0001;
pub const FLAG_FAMILY_ID: u32 = 0x0000_2000;
pub const RP2040_FAMILY_ID: u32 = 0xE48B_FF56;
pub const BLOCK: usize = 512;
const MAX_PAYLOAD: usize = 476;

/// The XIP window's flash base, and the Pico's 2 MiB W25Q16JV.
pub const FLASH_BASE: u32 = 0x1000_0000;
pub const FLASH_SIZE: usize = 2 * 1024 * 1024;
/// Erased flash reads as ones.
pub const ERASED: u8 = 0xFF;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Uf2Error {
    /// A block's magics are wrong.
    NotUf2,
    /// Blocks carry some other chip family's ID and none carries the RP2040's.
    WrongFamily(u32),
    /// A block writes outside the 2 MiB flash.
    OutsideFlash(u32),
    /// A block's payload size is not possible.
    BadPayload,
    /// The file has no block for main flash.
    Empty,
    /// A raw image is bigger than the flash.
    TooBig(usize),
}

impl std::fmt::Display for Uf2Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Uf2Error::NotUf2 => write!(f, "not a UF2 file"),
            Uf2Error::WrongFamily(id) => {
                write!(f, "UF2 family {id:#010x} is not the RP2040's")
            }
            Uf2Error::OutsideFlash(a) => write!(f, "UF2 block at {a:#010x} is outside flash"),
            Uf2Error::BadPayload => write!(f, "UF2 block with an impossible payload size"),
            Uf2Error::Empty => write!(f, "UF2 file has nothing for flash"),
            Uf2Error::TooBig(n) => write!(f, "{n} bytes do not fit the 2 MiB flash"),
        }
    }
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Whether `bytes` starts like a UF2 file.
pub fn is_uf2(bytes: &[u8]) -> bool {
    bytes.len() >= BLOCK && word(bytes, 0) == MAGIC_START0 && word(bytes, 4) == MAGIC_START1
}

/// The flash contents a UF2 file writes, from offset 0 up to the end of the
/// last block, erased where no block writes. Blocks for another family, or
/// not for main flash, are skipped, as the bootrom's UF2 loader does.
pub fn parse(bytes: &[u8]) -> Result<Vec<u8>, Uf2Error> {
    if bytes.len() % BLOCK != 0 || !is_uf2(bytes) {
        return Err(Uf2Error::NotUf2);
    }
    let mut flash: Vec<u8> = Vec::new();
    let mut other_family = None;
    for b in bytes.chunks_exact(BLOCK) {
        if word(b, 0) != MAGIC_START0 || word(b, 4) != MAGIC_START1 || word(b, 508) != MAGIC_END {
            return Err(Uf2Error::NotUf2);
        }
        let flags = word(b, 8);
        if flags & FLAG_NOT_MAIN_FLASH != 0 {
            continue;
        }
        if flags & FLAG_FAMILY_ID != 0 && word(b, 28) != RP2040_FAMILY_ID {
            other_family = Some(word(b, 28));
            continue;
        }
        let addr = word(b, 12);
        let len = word(b, 16) as usize;
        if len > MAX_PAYLOAD {
            return Err(Uf2Error::BadPayload);
        }
        let off = addr.wrapping_sub(FLASH_BASE) as usize;
        if addr < FLASH_BASE || off + len > FLASH_SIZE {
            return Err(Uf2Error::OutsideFlash(addr));
        }
        if flash.len() < off + len {
            flash.resize(off + len, ERASED);
        }
        flash[off..off + len].copy_from_slice(&b[32..32 + len]);
    }
    if flash.is_empty() {
        return Err(other_family.map_or(Uf2Error::Empty, Uf2Error::WrongFamily));
    }
    Ok(flash)
}

/// The flash an uploaded file stands for: a UF2 file's blocks, or a raw
/// image from offset 0.
pub fn flash_from_upload(bytes: &[u8]) -> Result<Vec<u8>, Uf2Error> {
    if is_uf2(bytes) {
        return parse(bytes);
    }
    if bytes.is_empty() {
        return Err(Uf2Error::Empty);
    }
    if bytes.len() > FLASH_SIZE {
        return Err(Uf2Error::TooBig(bytes.len()));
    }
    Ok(bytes.to_vec())
}

/// Build a UF2 file from a flash image, 256 bytes a block as `elf2uf2` and
/// `picotool` write them, skipping pages that are all erased.
pub fn build(flash: &[u8]) -> Vec<u8> {
    let pages: Vec<usize> = (0..flash.len())
        .step_by(256)
        .filter(|&p| {
            flash[p..(p + 256).min(flash.len())]
                .iter()
                .any(|&b| b != ERASED)
        })
        .collect();
    let mut out = Vec::with_capacity(pages.len() * BLOCK);
    for (n, &p) in pages.iter().enumerate() {
        let mut b = [0u8; BLOCK];
        let data = &flash[p..(p + 256).min(flash.len())];
        let put = |b: &mut [u8; BLOCK], at: usize, v: u32| {
            b[at..at + 4].copy_from_slice(&v.to_le_bytes())
        };
        put(&mut b, 0, MAGIC_START0);
        put(&mut b, 4, MAGIC_START1);
        put(&mut b, 8, FLAG_FAMILY_ID);
        put(&mut b, 12, FLASH_BASE + p as u32);
        put(&mut b, 16, 256);
        put(&mut b, 20, n as u32);
        put(&mut b, 24, pages.len() as u32);
        put(&mut b, 28, RP2040_FAMILY_ID);
        b[32..32 + data.len()].copy_from_slice(data);
        if data.len() < 256 {
            b[32 + data.len()..32 + 256].fill(ERASED);
        }
        put(&mut b, 508, MAGIC_END);
        out.extend_from_slice(&b);
    }
    out
}

/// A flash sector: the unit the packed form keeps or leaves out.
pub const SECTOR: usize = 0x1000;
/// The packed form's tag.
pub const PACK_TAG: &[u8; 4] = b"RPFL";

/// Pack a flash image for the circuit file: a tag, the image's length, then
/// every run of 4 KiB sectors that are not all erased as `offset, length,
/// bytes` (little-endian `u32`s).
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
    if size > FLASH_SIZE {
        return None;
    }
    let mut flash = vec![ERASED; size];
    let mut at = 8;
    while at < packed.len() {
        let off = word(at)?;
        let len = word(at + 4)?;
        let data = packed.get(at + 8..at + 8 + len)?;
        flash
            .get_mut(off..off.checked_add(len)?)?
            .copy_from_slice(data);
        at += 8 + len;
    }
    Some(flash)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(flags: u32, addr: u32, payload: &[u8], family: u32) -> [u8; BLOCK] {
        let mut b = [0u8; BLOCK];
        let put = |b: &mut [u8; BLOCK], at: usize, v: u32| {
            b[at..at + 4].copy_from_slice(&v.to_le_bytes())
        };
        put(&mut b, 0, MAGIC_START0);
        put(&mut b, 4, MAGIC_START1);
        put(&mut b, 8, flags);
        put(&mut b, 12, addr);
        put(&mut b, 16, payload.len() as u32);
        put(&mut b, 28, family);
        b[32..32 + payload.len()].copy_from_slice(payload);
        put(&mut b, 508, MAGIC_END);
        b
    }

    #[test]
    fn blocks_land_at_their_flash_offsets_with_gaps_erased() {
        let mut file = Vec::new();
        file.extend_from_slice(&block(
            FLAG_FAMILY_ID,
            0x1000_0100,
            &[1, 2, 3],
            RP2040_FAMILY_ID,
        ));
        file.extend_from_slice(&block(
            FLAG_FAMILY_ID,
            0x1000_0000,
            &[9; 4],
            RP2040_FAMILY_ID,
        ));
        let flash = parse(&file).unwrap();
        assert_eq!(flash.len(), 0x103);
        assert_eq!(&flash[..4], &[9; 4]);
        assert_eq!(flash[4], ERASED);
        assert_eq!(&flash[0x100..], &[1, 2, 3]);
    }

    #[test]
    fn other_families_and_non_flash_blocks_are_skipped() {
        let mut file = Vec::new();
        // An RP2350 ARM-secure block (family 0xE48BFF59) and a block marked
        // "not main flash".
        file.extend_from_slice(&block(FLAG_FAMILY_ID, 0x1000_0000, &[7], 0xE48B_FF59));
        file.extend_from_slice(&block(FLAG_NOT_MAIN_FLASH, 0x1000_0000, &[8], 0));
        assert_eq!(parse(&file), Err(Uf2Error::WrongFamily(0xE48B_FF59)));
        file.extend_from_slice(&block(0, 0x1000_0000, &[5], 0));
        assert_eq!(parse(&file).unwrap(), vec![5], "no family ID: taken");
    }

    #[test]
    fn malformed_files_are_refused() {
        assert_eq!(parse(&[0; 512]), Err(Uf2Error::NotUf2));
        let mut b = block(0, 0x1000_0000, &[1], 0);
        b[508] = 0;
        assert_eq!(parse(&b), Err(Uf2Error::NotUf2));
        let b = block(0, 0x2000_0000, &[1], 0);
        assert_eq!(parse(&b), Err(Uf2Error::OutsideFlash(0x2000_0000)));
        let b = block(0, 0x1000_0000 + FLASH_SIZE as u32 - 1, &[1, 2], 0);
        assert!(matches!(parse(&b), Err(Uf2Error::OutsideFlash(_))));
    }

    #[test]
    fn uploads_take_uf2_or_raw_images() {
        let raw = vec![0x55u8; 300];
        assert_eq!(flash_from_upload(&raw).unwrap(), raw);
        let uf2 = build(&raw);
        assert_eq!(uf2.len(), 2 * BLOCK, "two 256-byte pages");
        let back = flash_from_upload(&uf2).unwrap();
        assert_eq!(&back[..300], &raw[..]);
        assert!(
            back[300..].iter().all(|&b| b == ERASED),
            "padded with erased bytes"
        );
        assert!(flash_from_upload(&[]).is_err());
        assert_eq!(
            flash_from_upload(&vec![0; FLASH_SIZE + 1]),
            Err(Uf2Error::TooBig(FLASH_SIZE + 1))
        );
    }

    #[test]
    fn packing_keeps_only_used_sectors_and_round_trips() {
        let mut flash = vec![ERASED; 5 * SECTOR];
        flash[10] = 1;
        flash[3 * SECTOR + 5] = 2;
        let packed = pack(&flash);
        // Tag, size, and two runs of one sector each.
        assert_eq!(packed.len(), 8 + 2 * (8 + SECTOR));
        assert_eq!(unpack(&packed).unwrap(), flash);
        assert!(unpack(b"RPFL").is_none());
        assert!(unpack(&packed[..packed.len() - 1]).is_none());
    }

    #[test]
    fn arduino_cli_uf2_holds_boot2_and_the_vector_table() {
        // `arduino-cli compile --fqbn rp2040:rp2040:rpipico:usbstack=nousb`
        // of fixtures/rp2040/blink.ino.txt: 220 blocks of 256 bytes, every
        // one tagged with the RP2040 family.
        let file = include_bytes!("../../tests/fixtures/rp2040/blink.uf2");
        assert_eq!(file.len(), 220 * BLOCK);
        let flash = flash_from_upload(file).unwrap();
        assert_eq!(flash.len(), 220 * 256, "the pages are contiguous");
        let w = |at: usize| word(&flash, at);
        // boot2's last word is its CRC-32/MPEG-2 (checked by the ROM); the
        // vector table follows at 0x100: the stack top (end of SRAM,
        // 0x20042000) and a Thumb reset handler in flash.
        assert_eq!(w(252), 0x7A4E_B274);
        assert_eq!(w(0x100), 0x2004_2000);
        assert_eq!(w(0x104) & 0xFF00_0001, 0x1000_0001);
        // Packing keeps it whole.
        assert_eq!(unpack(&pack(&flash)).unwrap(), flash);
    }
}

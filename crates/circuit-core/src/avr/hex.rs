// SPDX-License-Identifier: GPL-2.0-or-later
//! The Intel HEX loader, the program image it produces, and flash loading.
//!
//! Intel HEX is what `arduino-cli` emits and what the circuit file carries, so
//! this is the only firmware format the core parses. Records are checked for
//! their checksum, extended-address records move the base, and anything
//! beyond the 32 KiB of flash is refused rather than silently wrapped.

use std::collections::BTreeMap;
use std::fmt;

use super::*;

/// A program image: `bytes` loaded so that byte `n` lands at flash byte
/// address `start + n`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HexImage {
    pub start: u32,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AvrError {
    /// A line does not start with `:`, or its length disagrees with the
    /// record body.
    BadRecord(usize),
    /// A non-hex digit inside a record.
    BadDigit(usize),
    /// A record whose checksum does not add up.
    BadChecksum(usize),
    /// A record type this loader does not know.
    UnsupportedType(usize, u8),
    /// Program data beyond the emulated flash.
    OutOfFlash(usize, u32),
}

impl fmt::Display for AvrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AvrError::BadRecord(l) => write!(f, "line {l}: malformed record"),
            AvrError::BadDigit(l) => write!(f, "line {l}: non-hex digit"),
            AvrError::BadChecksum(l) => write!(f, "line {l}: bad checksum"),
            AvrError::UnsupportedType(l, t) => {
                write!(f, "line {l}: unsupported record type {t:02X}")
            }
            AvrError::OutOfFlash(l, a) => {
                write!(f, "line {l}: address {a:#06x} is beyond the emulated flash")
            }
        }
    }
}

impl std::error::Error for AvrError {}

fn hex_val(c: u8) -> Option<u32> {
    match c {
        b'0'..=b'9' => Some((c - b'0') as u32),
        b'a'..=b'f' => Some((c - b'a' + 10) as u32),
        b'A'..=b'F' => Some((c - b'A' + 10) as u32),
        _ => None,
    }
}

fn hexn(s: &str) -> Option<u32> {
    let mut v = 0u32;
    for c in s.bytes() {
        v = v * 16 + hex_val(c)?;
    }
    Some(v)
}

fn hex2(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    Some(hex_val(b[0])? * 16 + hex_val(b[1])?)
}

/// Parse an Intel HEX file into one contiguous image.
///
/// Supports the record types the Arduino toolchain emits: `00` data, `01`
/// end-of-file, `02` extended segment address and `04` extended linear
/// address. Start-address records (`03`/`05`) are skipped: the reset vector
/// is fixed on the AVR, and avr-objcopy only emits them for bootloaders.
///
/// Gaps between records are filled with `0xFF`, the erased-flash level, so a
/// program image round-trips through [`b64_encode`] and [`load_image`]
/// unchanged.
pub fn parse_hex(text: &str) -> Result<HexImage, AvrError> {
    let mut mem: BTreeMap<u32, u8> = BTreeMap::new();
    let mut base: u32 = 0;
    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let body = match line.strip_prefix(':') {
            Some(b) => b,
            None => return Err(AvrError::BadRecord(line_no)),
        };
        if body.len() < 10 || body.len() % 2 != 0 {
            return Err(AvrError::BadRecord(line_no));
        }
        let count = hex2(&body[0..2]).ok_or(AvrError::BadDigit(line_no))? as usize;
        let addr = hexn(&body[2..6]).ok_or(AvrError::BadDigit(line_no))?;
        let rectype = hex2(&body[6..8]).ok_or(AvrError::BadDigit(line_no))? as u8;
        if body.len() != 10 + count * 2 {
            return Err(AvrError::BadRecord(line_no));
        }
        let mut sum: u32 = count as u32 + (addr & 0xFF) + (addr >> 8) + u32::from(rectype);
        let mut data = Vec::with_capacity(count);
        for i in 0..count {
            let v = hex2(&body[8 + i * 2..10 + i * 2]).ok_or(AvrError::BadDigit(line_no))?;
            sum += v;
            data.push(v as u8);
        }
        let check =
            hex2(&body[8 + count * 2..10 + count * 2]).ok_or(AvrError::BadDigit(line_no))?;
        if (sum + check) & 0xFF != 0 {
            return Err(AvrError::BadChecksum(line_no));
        }
        match rectype {
            0x00 => {
                let full = base + addr;
                for (i, b) in data.iter().enumerate() {
                    mem.insert(full + i as u32, *b);
                }
            }
            0x01 => break,
            0x02 => base = ((data[0] as u32) << 8 | data[1] as u32) << 4,
            0x04 => base = (data[0] as u32) << 24 | (data[1] as u32) << 16,
            0x03 | 0x05 => {}
            _ => return Err(AvrError::UnsupportedType(line_no, rectype)),
        }
    }
    let flash_bytes = (FLASH_WORDS * 2) as u32;
    let (start, end) = match (mem.keys().next(), mem.keys().next_back()) {
        (Some(&lo), Some(&hi)) => {
            if hi >= flash_bytes {
                return Err(AvrError::OutOfFlash(0, hi));
            }
            (lo, hi + 1)
        }
        // A file with no data records loads nothing; the empty image is a
        // legitimate state ("no firmware"), not an error.
        _ => return Ok(HexImage::default()),
    };
    let start = start & !1; // word-align: the AVR fetches words
    let mut bytes = vec![0xFFu8; (end - start) as usize];
    for (a, v) in &mem {
        bytes[(*a - start) as usize] = *v;
    }
    Ok(HexImage { start, bytes })
}

/// Copy an image into the core's flash ([`Avr::load_image`]).
pub fn load_image(avr: &mut Avr, image: &HexImage) {
    avr.load_image(image);
}

impl Avr {
    /// Copy a program image into flash, byte-aligned at `image.start`.
    pub fn load_image(&mut self, image: &HexImage) {
        for (i, b) in image.bytes.iter().enumerate() {
            let addr = image.start as usize + i;
            let word = addr >> 1;
            if word < FLASH_WORDS {
                let old = self.flash[word];
                self.flash[word] = if addr & 1 == 0 {
                    (old & 0xFF00) | u16::from(*b)
                } else {
                    (old & 0x00FF) | (u16::from(*b) << 8)
                };
            }
        }
    }

    /// Replace the whole flash with an image (erasing everything else), then
    /// reset the core so the new firmware runs from its reset vector. Used
    /// when firmware is loaded or swapped; the circuit file restore path goes
    /// through [`Avr::load_image`] on fresh zeroed-out flash instead.
    pub fn load_program(&mut self, image: &HexImage) {
        self.flash.iter_mut().for_each(|w| *w = 0xFFFF);
        self.load_image(image);
        self.reset_cpu();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build an Intel HEX record line with its checksum appended.
    fn hexline(body: &str) -> String {
        let mut sum = 0u32;
        let b = body.as_bytes();
        let mut i = 0;
        while i < b.len() {
            sum += u32::from_str_radix(&body[i..i + 2], 16).unwrap();
            i += 2;
        }
        format!(":{body}{:02X}", (!sum + 1) & 0xFF)
    }

    #[test]
    fn hex_loader_handles_a_two_record_file() {
        let hex = format!(
            "{}\n{}\n{}\n",
            hexline("100000000C9434000C9446000C9448000C944A00"),
            hexline("08007E000C9400000C940000"),
            hexline("00000001")
        );
        let img = parse_hex(&hex).expect("parses");
        assert_eq!(img.start, 0);
        assert_eq!(img.bytes[0..6], [0x0C, 0x94, 0x34, 0x00, 0x0C, 0x94]);
        assert_eq!(img.bytes[0x40], 0xFF, "the gap is erased flash");
        assert_eq!(img.bytes[0x7E], 0x0C);
        assert_eq!(img.bytes.len(), 0x86);
    }

    #[test]
    fn hex_loader_skips_the_record_after_end_of_file() {
        let hex = format!(
            "{}\n{}\n{}\n",
            hexline("020000000C94"),
            hexline("00000001"),
            hexline("020010000C94")
        );
        let img = parse_hex(&hex).expect("parses");
        assert_eq!(img.bytes, vec![0x0C, 0x94], "data after EOF is ignored");
    }

    #[test]
    fn a_file_with_no_data_records_is_an_empty_image() {
        let img = parse_hex(&format!("{}\n", hexline("00000001"))).expect("parses");
        assert_eq!(img, HexImage::default());
    }

    #[test]
    fn hex_loader_rejects_a_bad_checksum() {
        let hex = ":020000000C9400\n"; // correct checksum is 6A
        assert_eq!(parse_hex(hex), Err(AvrError::BadChecksum(1)));
    }

    #[test]
    fn hex_loader_applies_extended_address_records() {
        // Type 04 selects the 64 Ki bank (zero here, as on a plain sketch
        // hex); type 02 shifts a 16-bit paragraph by four: 0x0E00 << 4.
        let hex = format!(
            "{}\n{}\n{}\n{}\n",
            hexline("020000040000"),
            hexline("020000020E00"),
            hexline("0f000000112233445566778899AABBCCDDEEFF"),
            hexline("00000001")
        );
        let img = parse_hex(&hex).expect("parses");
        assert_eq!(img.start, 0xE000);
        assert_eq!(img.bytes.len(), 15);
        assert_eq!(img.bytes[0], 0x11);
        assert_eq!(img.bytes[14], 0xFF);
    }

    #[test]
    fn hex_loader_flags_records_beyond_the_flash() {
        let hex = format!(
            "{}\n{}\n{}\n",
            hexline("020000040002"), // linear base 0x20000, past 64 Ki
            hexline("0f000000112233445566778899AABBCCDDEEFF"),
            hexline("00000001")
        );
        assert!(matches!(parse_hex(&hex), Err(AvrError::OutOfFlash(..))));
    }

    #[test]
    fn load_image_writes_words_little_endian() {
        let mut avr = Avr::new();
        load_image(
            &mut avr,
            &HexImage {
                start: 2,
                bytes: vec![0x34, 0x12, 0x78, 0x56],
            },
        );
        assert_eq!(avr.fetch_word(1), 0x1234);
        assert_eq!(avr.fetch_word(2), 0x5678);
    }

    #[test]
    fn load_program_erases_before_writing() {
        let mut avr = Avr::new();
        avr.load_program(&HexImage {
            start: 0,
            bytes: vec![0x11, 0x22, 0x33, 0x44],
        });
        assert_eq!(avr.fetch_word(0), 0x2211);
        avr.load_program(&HexImage {
            start: 0,
            bytes: vec![0x99],
        });
        assert_eq!(avr.fetch_word(1), 0xFFFF, "the old 0x4433 is gone");
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! Base64 (URL-safe alphabet), the firmware carrier inside the circuit file.
//!
//! The circuit-file tokenizer splits on `" +\t\n\r\f"` — the same delimiter
//! set Java's `StringTokenizer` used everywhere in the original — and `+` is
//! in that set, so standard base64 would chop firmware tokens apart at every
//! `+`. The URL-safe variant cannot; decoding accepts both alphabets.

/// The URL-safe alphabet (`-` and `_` in place of `+` and `/`).
///
/// The circuit-file tokenizer splits on `" +\t\n\r\f"` — the same
/// delimiter set Java's `StringTokenizer` used everywhere in the original —
/// and `+` is in that set. Standard base64 would therefore chop firmware
/// tokens apart at every `+`; the URL-safe variant cannot. `b64_decode`
/// accepts both alphabets.
const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64 (URL-safe alphabet) with `=` padding — a token that survives the
/// circuit-file tokenizer unchanged.
pub fn b64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        out.push(B64_CHARS[(n >> 18) as usize & 63] as char);
        out.push(B64_CHARS[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64_CHARS[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_CHARS[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Decode standard base64 (with or without padding); `None` on anything that
/// is not valid base64.
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return Some(vec![]);
    }
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'-' | b'+' => Some(62),
            b'_' | b'/' => Some(63),
            _ => None,
        }
    };
    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 3);
    for &c in bytes {
        if c == b'=' {
            break;
        }
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_every_byte_value() {
        let all: Vec<u8> = (0..=255u8).collect();
        assert_eq!(b64_decode(&b64_encode(&all)).unwrap(), all);
        assert_eq!(b64_encode(b"Man"), "TWFu");
        assert_eq!(b64_encode(b"Ma"), "TWE=");
        assert_eq!(b64_encode(b"M"), "TQ==");
        assert_eq!(b64_encode(&[]), "");
        assert_eq!(b64_decode("TWFu"), Some(b"Man".to_vec()));
        assert_eq!(b64_decode("TWE="), Some(b"Ma".to_vec()));
        assert_eq!(b64_decode("TQ=="), Some(b"M".to_vec()));
        assert_eq!(b64_decode(""), Some(vec![]));
        assert_eq!(b64_decode("T!Fu"), None);
    }

    #[test]
    fn base64_output_survives_the_circuit_file_tokenizer() {
        // Every byte value appears, so every 6-bit group value appears:
        // nothing in the output may be a delimiter of `" +\t\n\r\f"`.
        let all: Vec<u8> = (0..=255u8).collect();
        let enc = b64_encode(&all);
        assert!(!enc.contains([' ', '+', '\t', '\n', '\r', '\x0C']), "{enc}");
        // Bytes that land on indexes 62/63: the encoder emits `-`/`_`, and
        // both alphabets decode (hand-pasted standard tokens still load).
        assert_eq!(b64_encode(&[0xFF, 0xBF]), "_78=");
        assert_eq!(b64_decode("_78="), Some(vec![0xFF, 0xBF]));
        assert_eq!(b64_decode("/78="), Some(vec![0xFF, 0xBF]));
    }
}

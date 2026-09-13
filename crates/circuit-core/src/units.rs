//! Number and unit formatting.
//!
//! Ports `CircuitElm`'s `getUnitText`/`getVoltageText`/... helpers, including
//! the `short` variant used on dense drawings. The Java original formats with
//! `NumberFormat.getFormat("####.###")` — at most three fractional digits, no
//! grouping, trailing zeros dropped, and round-half-to-even on exact ties.
//! Rust's `{:.n}` formatting rounds the exact binary value with ties to even as
//! well, so the visible results agree.

/// The Greek mu used for micro- prefixes.
pub const MU_STRING: &str = "\u{3bc}";
/// The ohm sign, used by the resistance displays.
pub const OHM_STRING: &str = "\u{3a9}";

// Mirrors `CircuitElm.SCALE_AUTO`, which only the GUI's scale picker reads.
#[allow(dead_code)]
const SCALE_AUTO: i32 = 0;
const SCALE_1: i32 = 1;
const SCALE_M: i32 = 2;
const SCALE_MU: i32 = 3;

/// Format with at most `max_frac` fractional digits, trailing zeros removed.
///
/// `-0.0` renders as `-0`, matching `DecimalFormat` rather than Rust's default
/// `-0.000`.
fn decimal(v: f64, max_frac: usize) -> String {
    if v.is_nan() {
        return "NaN".to_string();
    }
    if v.is_infinite() {
        return if v < 0.0 {
            "-\u{221e}".to_string()
        } else {
            "\u{221e}".to_string()
        };
    }
    let s = format!("{:.*}", max_frac, v);
    if s.contains('.') {
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        trimmed.to_string()
    } else {
        s
    }
}

/// `NumberFormat.getFormat("####.###")`
pub fn show_format(v: f64) -> String {
    decimal(v, 3)
}

/// `NumberFormat.getFormat("####.#")`
pub fn short_format(v: f64) -> String {
    decimal(v, 1)
}

pub fn format(v: f64, short: bool) -> String {
    if short {
        short_format(v)
    } else {
        show_format(v)
    }
}

pub fn get_unit_text(v: f64, u: &str) -> String {
    unit_text(v, u, false)
}

pub fn get_short_unit_text(v: f64, u: &str) -> String {
    unit_text(v, u, true)
}

fn unit_text(v: f64, u: &str, short: bool) -> String {
    let sp = if short { "" } else { " " };
    let va = v.abs();
    if va < 1e-14 {
        return format!("0{sp}{u}");
    }
    if va < 1e-9 {
        return format!("{}{sp}p{u}", format(v * 1e12, short));
    }
    if va < 1e-6 {
        return format!("{}{sp}n{u}", format(v * 1e9, short));
    }
    if va < 1e-3 {
        return format!("{}{sp}{MU_STRING}{u}", format(v * 1e6, short));
    }
    if va < 1.0 {
        return format!("{}{sp}m{u}", format(v * 1e3, short));
    }
    if va < 1e3 {
        return format!("{}{sp}{u}", format(v, short));
    }
    if va < 1e6 {
        return format!("{}{sp}k{u}", format(v * 1e-3, short));
    }
    if va < 1e9 {
        return format!("{}{sp}M{u}", format(v * 1e-6, short));
    }
    format!("{}{sp}G{u}", format(v * 1e-9, short))
}

pub fn get_voltage_text(v: f64) -> String {
    get_unit_text(v, "V")
}

pub fn get_voltage_dtext(v: f64) -> String {
    get_unit_text(v.abs(), "V")
}

pub fn get_current_text(i: f64) -> String {
    get_unit_text(i, "A")
}

pub fn get_current_dtext(i: f64) -> String {
    get_unit_text(i.abs(), "A")
}

pub fn get_time_text(v: f64) -> String {
    if v >= 60.0 {
        let mut v = v;
        let h = (v / 3600.0).floor();
        v -= 3600.0 * h;
        let m = (v / 60.0).floor();
        v -= 60.0 * m;
        if h == 0.0 {
            return format!(
                "{}:{}{}",
                m as i64,
                if v >= 10.0 { "" } else { "0" },
                show_format(v)
            );
        }
        return format!(
            "{}:{}{}:{}{}",
            h as i64,
            if m >= 10.0 { "" } else { "0" },
            m as i64,
            if v >= 10.0 { "" } else { "0" },
            show_format(v)
        );
    }
    get_unit_text(v, "s")
}

pub fn get_unit_text_with_scale(val: f64, utext: &str, scale: i32) -> String {
    match scale {
        SCALE_1 => format!("{} {}", show_format(val), utext),
        SCALE_M => format!("{} m{}", show_format(1e3 * val), utext),
        SCALE_MU => format!("{} {}{}", show_format(1e6 * val), MU_STRING, utext),
        _ => get_unit_text(val, utext),
    }
}

/// Parse a value entered into an edit dialog.
///
/// Supports the original's shorthand: `2k2` (2200), `4meg` (4e6), and an
/// optional `rms` suffix that is accepted and ignored. Returns `None` when the
/// text is not a number, so callers can leave the old value in place.
pub fn parse_units(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let t = t.strip_suffix("rms").unwrap_or(t).trim();
    // Plain number?
    if let Ok(v) = t.parse::<f64>() {
        return Some(v);
    }
    // Split into a leading numeric part, an optional SI prefix, and a
    // trailing numeric part (the `2k2` form).
    let bytes = t.as_bytes();
    let mut i = 0;
    while i < bytes.len()
        && (bytes[i].is_ascii_digit() || bytes[i] == b'.' || bytes[i] == b'+' || bytes[i] == b'-')
    {
        i += 1;
    }
    if i == 0 {
        return None;
    }
    let head: f64 = t[..i].parse().ok()?;
    let rest = &t[i..];
    if rest.is_empty() {
        return Some(head);
    }
    let lower = rest.to_ascii_lowercase();
    let (mult, tail) = if lower.starts_with("meg") {
        (1e6, &rest[3..])
    } else if lower.starts_with('k') {
        (1e3, &rest[1..])
    } else if lower.starts_with('m') {
        (1e-3, &rest[1..])
    } else if lower.starts_with('u') {
        (1e-6, &rest[1..])
    } else if lower.starts_with('n') {
        (1e-9, &rest[1..])
    } else if lower.starts_with('p') {
        (1e-12, &rest[1..])
    } else if lower.starts_with('g') {
        (1e9, &rest[1..])
    } else if lower.starts_with('t') {
        (1e12, &rest[1..])
    } else {
        (1.0, rest)
    };
    if tail.trim().is_empty() {
        return Some(head * mult);
    }
    // `2k2` => head * 1000 + 2 * (1000 / 10^len(tail))
    let tail_digits: f64 = tail.trim().parse().ok()?;
    let scale = 10f64.powi(tail.trim().len() as i32);
    Some(head * mult + tail_digits * (mult / scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_decimal_format() {
        assert_eq!(show_format(2.5678), "2.568");
        assert_eq!(show_format(2.0), "2");
        assert_eq!(show_format(-0.0), "-0");
        assert_eq!(show_format(1000.0), "1000");
        assert_eq!(short_format(2.5678), "2.6");
        assert_eq!(short_format(2.04), "2");
    }

    #[test]
    fn unit_prefixes() {
        assert_eq!(get_voltage_text(0.5), "500 mV");
        assert_eq!(get_voltage_text(1500.0), "1.5 kV");
        assert_eq!(get_short_unit_text(1500.0, "V"), "1.5kV");
        assert_eq!(get_current_text(2e-6), "2 \u{3bc}A");
        assert_eq!(get_voltage_text(0.0), "0 V");
    }

    #[test]
    fn time_text() {
        assert_eq!(get_time_text(3.5), "3.5 s");
        assert_eq!(get_time_text(90.0), "1:30");
        assert_eq!(get_time_text(3671.0), "1:01:11");
    }

    #[test]
    fn parses_edit_dialog_shorthand() {
        assert_eq!(parse_units("2k2"), Some(2200.0));
        assert_eq!(parse_units("4meg"), Some(4e6));
        assert_eq!(parse_units("470"), Some(470.0));
        assert_eq!(parse_units("1u"), Some(1e-6));
        assert_eq!(parse_units("abc"), None);
    }
}

//! RGB colour, ported from the original's `Color` class.
//!
//! The original keeps an optional raw CSS string so that [`Color::NONE`] can be
//! distinguished from black. That sentinel is meaningful to callers, so it is
//! preserved here rather than flattened to `(0,0,0)`.

/// An RGB colour with an optional raw CSS override.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: i32,
    pub g: i32,
    pub b: i32,
    /// When set, [`Color::hex_value`] returns this verbatim instead of building
    /// a `#rrggbb` string.
    text: Option<String>,
}

impl Color {
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const LIGHT_GRAY: Color = Color::rgb(192, 192, 192);
    pub const GRAY: Color = Color::rgb(128, 128, 128);
    pub const DARK_GRAY: Color = Color::rgb(64, 64, 64);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const RED: Color = Color::rgb(255, 0, 0);
    pub const PINK: Color = Color::rgb(255, 175, 175);
    pub const ORANGE: Color = Color::rgb(255, 200, 0);
    pub const YELLOW: Color = Color::rgb(255, 255, 0);
    pub const GREEN: Color = Color::rgb(0, 255, 0);
    pub const MAGENTA: Color = Color::rgb(255, 0, 255);
    pub const CYAN: Color = Color::rgb(0, 255, 255);
    pub const BLUE: Color = Color::rgb(0, 0, 255);

    pub const fn rgb(r: i32, g: i32, b: i32) -> Self {
        Color {
            r,
            g,
            b,
            text: None,
        }
    }

    /// The `Color.NONE` sentinel: carries an empty CSS string.
    pub fn none() -> Self {
        Color {
            r: 0,
            g: 0,
            b: 0,
            text: Some(String::new()),
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(&self.text, Some(t) if t.is_empty())
    }

    /// Parse `#rrggbb`, keeping the raw text so it round-trips.
    pub fn from_hex(text: &str) -> Self {
        let mut c = Color {
            r: 0,
            g: 0,
            b: 0,
            text: Some(text.to_string()),
        };
        if let Some(hex) = text.strip_prefix('#') {
            if hex.len() == 6 {
                if let (Ok(r), Ok(g), Ok(b)) = (
                    i32::from_str_radix(&hex[0..2], 16),
                    i32::from_str_radix(&hex[2..4], 16),
                    i32::from_str_radix(&hex[4..6], 16),
                ) {
                    c.r = r;
                    c.g = g;
                    c.b = b;
                }
            }
        }
        c
    }

    /// Create a mixture of `c1` and `c2`; `mix = 0` yields `c1`.
    /// Truncation is deliberate — it matches the original's `(int)` cast.
    pub fn mix(c1: &Color, c2: &Color, mix: f64) -> Self {
        let m0 = 1.0 - mix;
        Color {
            r: (c1.r as f64 * m0 + c2.r as f64 * mix) as i32,
            g: (c1.g as f64 * m0 + c2.g as f64 * mix) as i32,
            b: (c1.b as f64 * m0 + c2.b as f64 * mix) as i32,
            text: None,
        }
    }

    /// The raw CSS string, when the colour was created from one.
    pub fn raw_text(&self) -> Option<&str> {
        match &self.text {
            Some(t) if !t.is_empty() => Some(t.as_str()),
            _ => None,
        }
    }

    /// A `#rrggbb` string, or the raw override when one is present.
    pub fn hex_value(&self) -> String {
        if let Some(t) = &self.text {
            return t.clone();
        }
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_like_java() {
        // 0.5 between black and white truncates toward zero: 127, not 128.
        let m = Color::mix(&Color::BLACK, &Color::WHITE, 0.5);
        assert_eq!((m.r, m.g, m.b), (127, 127, 127));
    }

    #[test]
    fn hex_roundtrip() {
        assert_eq!(Color::rgb(0, 255, 16).hex_value(), "#00ff10");
        assert_eq!(Color::from_hex("#3f0a99").hex_value(), "#3f0a99");
        assert!(Color::none().is_none());
    }
}

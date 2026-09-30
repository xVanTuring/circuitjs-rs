// SPDX-License-Identifier: GPL-2.0-or-later
//! The text-measurement cache that keeps rendering off the JS boundary.
//!
//! This is a derivative work of CircuitJS1 (Copyright (C) Paul Falstad and
//! Iain Sharp), which is GPL-2.0-or-later.
//!
//! Elements measure their own labels while drawing, and a frame of a
//! medium-sized circuit asks for the same handful of strings (node voltages,
//! unit suffixes, part names) over and over. The browser's `measureText` is a
//! real call into JavaScript, so the answers are kept here. Only the *sizes*
//! asked for are cached, never the font: `(text, size, bold)` is the whole key,
//! which is exact because the caller's font must be a function of the size and
//! weight it passes in.

use std::collections::HashMap;

/// How many distinct strings to remember before starting over.
///
/// A circuit's labels change as the simulation runs (every voltage reading is
/// its own string), so the cache would otherwise grow without bound over a long
/// session. 16 k entries is far more than one frame needs and small enough to
/// drop wholesale when it fills.
const MAX_ENTRIES: usize = 16 * 1024;

#[derive(Default)]
pub struct MetricsCache {
    cache: HashMap<(String, u64), f64>,
}

impl MetricsCache {
    /// The cache key for one measurement.
    ///
    /// The size and weight are folded into one `u64` so the key is a plain
    /// `(String, u64)`: the size's bit pattern, with the top bit flipped for
    /// bold. Sizes are positive, so the flip cannot collide with a real size.
    pub fn key(text: &str, size_px: f64, bold: bool) -> (String, u64) {
        let bits = if bold {
            size_px.to_bits() ^ (1 << 63)
        } else {
            size_px.to_bits()
        };
        (text.to_string(), bits)
    }

    pub fn get(&mut self, text: &str, size_px: f64, bold: bool) -> Option<f64> {
        self.cache.get(&Self::key(text, size_px, bold)).copied()
    }

    pub fn insert(&mut self, text: &str, size_px: f64, bold: bool, width: f64) {
        if self.cache.len() >= MAX_ENTRIES {
            self.cache.clear();
        }
        self.cache.insert(Self::key(text, size_px, bold), width);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.cache.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }

    #[cfg(test)]
    pub fn clear(&mut self) {
        self.cache.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_separates_size_and_weight() {
        assert_ne!(
            MetricsCache::key("V", 12.0, false),
            MetricsCache::key("V", 12.0, true)
        );
        assert_ne!(
            MetricsCache::key("V", 12.0, false),
            MetricsCache::key("V", 13.0, false)
        );
        assert_ne!(
            MetricsCache::key("V", 12.0, false),
            MetricsCache::key("I", 12.0, false)
        );
        assert_eq!(
            MetricsCache::key("V", 12.0, false),
            MetricsCache::key("V", 12.0, false)
        );
    }

    #[test]
    fn a_hit_returns_the_stored_width() {
        let mut c = MetricsCache::default();
        assert!(c.is_empty());
        assert_eq!(c.get("2.2kΩ", 12.0, false), None);
        c.insert("2.2kΩ", 12.0, false, 31.5);
        assert_eq!(c.get("2.2kΩ", 12.0, false), Some(31.5));
        assert_eq!(c.get("2.2kΩ", 12.0, true), None);
        assert_eq!(c.len(), 1);
        c.clear();
        assert!(c.is_empty());
    }

    #[test]
    fn the_cache_stops_growing_at_the_bound() {
        let mut c = MetricsCache::default();
        for i in 0..(MAX_ENTRIES + 100) {
            c.insert(&format!("label {i}"), 12.0, false, 1.0);
        }
        assert!(c.len() <= MAX_ENTRIES);
    }
}

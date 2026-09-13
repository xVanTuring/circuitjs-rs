// SPDX-License-Identifier: GPL-2.0-or-later
//! The CircuitJS1 text format — a port of the bundled `StringTokenizer`,
//! `CirSim.readCircuit`, `CirSim.readOptions` and `CirSim.dumpCircuit`
//! (Copyright (C) Paul Falstad and Iain Sharp).
//!
//! The tokenizer reproduces GNU Classpath's `StringTokenizer` semantics
//! precisely: runs of delimiters collapse, empty tokens never appear, and
//! `has_more` advances past leading delimiters. That matters because element
//! readers mix `has_more`/`next` with "collect the rest as text".

use std::collections::HashSet;

use crate::elm::registry::create_ce;
use crate::models::ModelStore;
use crate::scope::Scope;
use crate::sim::{Adjustable, Simulator, RC_NO_CENTER, RC_RETAIN, RC_SUBCIRCUITS};

/// Port of the bundled `StringTokenizer`.
pub struct Tokens {
    s: Vec<char>,
    pos: usize,
    delim: Vec<char>,
}

impl Tokens {
    /// Uses the delimiter set every call site in the original passed:
    /// `" +\t\n\r\f"`.
    pub fn new(s: &str) -> Self {
        Tokens {
            s: s.chars().collect(),
            pos: 0,
            delim: " +\t\n\r\x0C".chars().collect(),
        }
    }

    pub fn with_delims(s: &str, delim: &str) -> Self {
        Tokens {
            s: s.chars().collect(),
            pos: 0,
            delim: delim.chars().collect(),
        }
    }

    fn is_delim(&self, c: char) -> bool {
        self.delim.contains(&c)
    }

    /// Port of `hasMoreTokens`, which advances `pos` past delimiters.
    pub fn has_more(&mut self) -> bool {
        while self.pos < self.s.len() && self.is_delim(self.s[self.pos]) {
            self.pos += 1;
        }
        self.pos < self.s.len()
    }

    /// Port of `nextToken()`.
    ///
    /// The name is kept from the Java original even though it shadows the
    /// `Iterator` method; callers read exactly like the source they were
    /// ported from.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<String> {
        if self.pos < self.s.len() && self.is_delim(self.s[self.pos]) {
            self.pos += 1;
            while self.pos < self.s.len() && self.is_delim(self.s[self.pos]) {
                self.pos += 1;
            }
        }
        if self.pos < self.s.len() {
            let start = self.pos;
            self.pos += 1;
            while self.pos < self.s.len() && !self.is_delim(self.s[self.pos]) {
                self.pos += 1;
            }
            return Some(self.s[start..self.pos].iter().collect());
        }
        None
    }

    /// Text remainders are collected with this; it is `next_token`.
    pub fn next_string(&mut self) -> Option<String> {
        self.next()
    }

    pub fn next_i32(&mut self) -> Option<i32> {
        let t = self.next()?;
        t.parse::<i32>().ok()
    }

    pub fn next_f64(&mut self) -> Option<f64> {
        let t = self.next()?;
        t.parse::<f64>().ok()
    }

    /// Hex without a `0x` prefix, as `Integer.parseInt(s, 16)`.
    pub fn next_hex_i32(&mut self) -> Option<i32> {
        let t = self.next()?;
        i32::from_str_radix(&t, 16).ok()
    }

    /// Port of `Scope.importDecOrHex` — an `x` prefix selects hex.
    pub fn next_dec_or_hex(&mut self) -> Option<i32> {
        let t = self.next()?;
        if let Some(rest) = t.strip_prefix('x') {
            i32::from_str_radix(rest, 16).ok()
        } else {
            t.parse::<i32>().ok()
        }
    }
}

/// Read the text-format circuit into `sim`, replacing whatever was loaded
/// unless [`RC_RETAIN`] is set.
pub fn read_circuit(sim: &mut Simulator, text: &str, flags: u32) {
    if flags & RC_RETAIN == 0 {
        sim.elms.clear();
        sim.scopes.clear();
        sim.adjustables.clear();
        sim.st.t = 0.0;
        sim.st.time_step_accum = 0.0;
        sim.st.time_step_count = 0;
        sim.hint_type = -1;
        sim.st.max_time_step = 5e-6;
        sim.st.min_time_step = 50e-12;
        sim.st.adjust_time_step = false;
        sim.st.dots = false;
        sim.st.grid_size = 16;
        sim.st.power_check = false;
        sim.st.volts_check = true;
        sim.st.show_values = true;
        sim.st.speed_bar = 117.0;
        sim.st.current_bar = 50.0;
        sim.st.power_bar = 50.0;
        sim.st.voltage_range = 5.0;
    }
    let subs = flags & RC_SUBCIRCUITS != 0;

    let chars: Vec<char> = text.chars().collect();
    let lines = split_lines(&chars);

    let mut models = std::mem::take(&mut sim.models);
    // Model definitions are resolved in a pre-pass so that an element may
    // reference a model defined later in the file. The original needed its
    // `updateModels()` second pass for exactly this reason.
    for line in &lines {
        read_model_line(line, &mut models);
    }

    for line in &lines {
        let mut toks = Tokens::new(line);
        if !toks.has_more() {
            continue;
        }
        let typ = match toks.next() {
            Some(t) => t,
            None => continue,
        };
        let Some(first) = typ.chars().next() else {
            continue;
        };
        let mut tint = first as i32;
        if subs && first != '.' {
            continue;
        }
        if tint == 'o' as i32 {
            let mut sc = Scope::new();
            sc.position = sim.scopes.len() as i32;
            if sc.undump(&mut toks, &sim.elms).is_err() {
                continue;
            }
            sim.scopes.push(sc);
            continue;
        }
        if tint == 'h' as i32 {
            read_hint(sim, &mut toks);
            continue;
        }
        if tint == '$' as i32 {
            read_options(sim, &mut toks);
            continue;
        }
        if tint == '!' as i32 || tint == '%' as i32 || tint == '?' as i32 || tint == 'B' as i32 {
            // Custom logic models were handled in the pre-pass; the afilter
            // directives are ignored, as in the original.
            continue;
        }
        if tint == '.' as i32 {
            continue;
        }
        if first.is_ascii_digit() {
            tint = match typ.parse::<i32>() {
                Ok(v) => v,
                Err(_) => continue,
            };
        }
        if tint == 34 || tint == 32 {
            continue;
        }
        if tint == 38 || tint == '&' as i32 {
            if let Some(e) = toks.next_i32() {
                if e >= 0 {
                    let edit_item = toks.next_i32().unwrap_or(0);
                    let min_value = toks.next_f64().unwrap_or(0.0);
                    let max_value = toks.next_f64().unwrap_or(0.0);
                    let mut text = toks.next().unwrap_or_default();
                    while let Some(t) = toks.next() {
                        text.push(' ');
                        text.push_str(&t);
                    }
                    sim.adjustables.push(Adjustable {
                        elm: e as usize,
                        edit_item: edit_item.max(0) as usize,
                        min_value,
                        max_value,
                        slider_text: crate::models::unescape(&text),
                        position: 0.0,
                    });
                }
            }
            continue;
        }

        let x1 = match toks.next_i32() {
            Some(v) => v,
            None => continue,
        };
        let y1 = match toks.next_i32() {
            Some(v) => v,
            None => continue,
        };
        let x2 = match toks.next_i32() {
            Some(v) => v,
            None => continue,
        };
        let y2 = match toks.next_i32() {
            Some(v) => v,
            None => continue,
        };
        let f = match toks.next_i32() {
            Some(v) => v,
            None => continue,
        };
        let grid = sim.st.grid_size;
        if let Some(ce) = create_ce(tint, x1, y1, x2, y2, f, &mut toks, &mut models, grid) {
            sim.elms.push(ce);
        }
        // Unknown dump types are skipped silently, matching the original's
        // "unrecognized dump type" message-and-continue.
    }

    sim.models = models;
    sim.revision += 1;
    sim.need_analyze();
    if flags & RC_NO_CENTER == 0 {
        // Centring only affected the GUI viewport.
    }
}

/// Split into lines, dropping the terminator. Faithful to the original's
/// `\n` / `\r` handling, including a final line with no terminator.
fn split_lines(chars: &[char]) -> Vec<String> {
    let mut out = Vec::new();
    let mut p = 0usize;
    while p < chars.len() {
        let mut l = 0usize;
        let mut found = false;
        while l < chars.len() - p {
            if chars[l + p] == '\n' || chars[l + p] == '\r' {
                let term = l;
                l += 1;
                if l + p < chars.len() && chars[l + p] == '\n' {
                    l += 1;
                }
                out.push(chars[p..p + term].iter().collect());
                found = true;
                break;
            }
            l += 1;
        }
        if !found {
            out.push(chars[p..].iter().collect());
            break;
        }
        p += l;
    }
    out
}

/// Handle a `34`, `32`, `!` or `.` model-definition line.
fn read_model_line(line: &str, models: &mut ModelStore) {
    let mut toks = Tokens::new(line);
    if !toks.has_more() {
        return;
    }
    let typ = match toks.next() {
        Some(t) => t,
        None => return,
    };
    let Some(first) = typ.chars().next() else {
        return;
    };
    let mut tint = first as i32;
    if first.is_ascii_digit() {
        tint = match typ.parse::<i32>() {
            Ok(v) => v,
            Err(_) => return,
        };
    }
    match tint {
        34 => {
            if let Some(name) = toks.next() {
                let name = crate::models::unescape(&name);
                let mut m = models.diode_with_name(&name);
                if m.undump(&mut toks).is_ok() {
                    models.diode.insert(name, m);
                }
            }
        }
        32 => {
            if let Some(name) = toks.next() {
                let name = crate::models::unescape(&name);
                let mut m = models.transistor_with_name(&name);
                if m.undump(&mut toks).is_ok() {
                    models.transistor.insert(name, m);
                }
            }
        }
        x if x == '!' as i32 => {
            if let Some(name) = toks.next() {
                let name = crate::models::unescape(&name);
                let mut m = models.custom_logic_with_name(&name);
                if m.undump(&mut toks).is_ok() {
                    models.custom_logic.insert(name, m);
                }
            }
        }
        x if x == '.' as i32 => {
            if let Some(name) = toks.next() {
                let name = crate::models::unescape(&name);
                let mut m = models.custom_composite_with_name(&name);
                if m.undump(&mut toks).is_ok() {
                    models.custom_composite.insert(name, m);
                }
            }
        }
        _ => {}
    }
}

/// Port of `CirSim.readHint`.
fn read_hint(sim: &mut Simulator, toks: &mut Tokens) {
    if let Some(t) = toks.next_i32() {
        sim.hint_type = t;
        sim.hint_item1 = toks.next_i32().unwrap_or(0);
        sim.hint_item2 = toks.next_i32().unwrap_or(0);
    }
}

/// Port of `CirSim.readOptions`.
pub fn read_options(sim: &mut Simulator, toks: &mut Tokens) {
    let flags = match toks.next_i32() {
        Some(f) => f,
        None => return,
    };
    sim.st.dots = flags & 1 != 0;
    sim.st.grid_size = if flags & 2 != 0 { 8 } else { 16 };
    sim.st.volts_check = flags & 4 == 0;
    sim.st.power_check = flags & 8 == 8;
    sim.st.show_values = flags & 16 == 0;
    sim.st.adjust_time_step = flags & 64 != 0;
    if let Some(mts) = toks.next_f64() {
        sim.st.max_time_step = mts;
        sim.st.time_step = mts;
    }
    if let Some(sp) = toks.next_f64() {
        // The original wrote the speed into an integer scrollbar, so the value
        // is truncated here too — the round trip depends on it.
        sim.st.speed_bar = ((10.0 * sp).ln() * 24.0 + 61.5).trunc();
    }
    if let Some(cb) = toks.next_i32() {
        sim.st.current_bar = cb as f64;
    }
    if let Some(vr) = toks.next_f64() {
        sim.st.voltage_range = vr;
    }
    if let Some(pb) = toks.next_i32() {
        sim.st.power_bar = pb as f64;
    }
    if let Some(mts) = toks.next_f64() {
        sim.st.min_time_step = mts;
    }
}

/// Port of `CirSim.dumpCircuit()`.
pub fn dump_circuit(sim: &Simulator) -> String {
    let mut f = 0;
    if sim.st.dots {
        f |= 1;
    }
    if sim.st.grid_size == 8 {
        f |= 2;
    }
    if !sim.st.volts_check {
        f |= 4;
    }
    if sim.st.power_check {
        f |= 8;
    }
    if !sim.st.show_values {
        f |= 16;
    }
    if sim.st.adjust_time_step {
        f |= 64;
    }
    let mut dump = format!(
        "$ {} {} {} {} {} {} {}\n",
        f,
        sim.st.max_time_step,
        sim.st.iter_count(),
        sim.st.current_bar,
        sim.st.voltage_range,
        sim.st.power_bar,
        sim.st.min_time_step
    );

    // The original deduplicated model definitions through a `dumped` flag on
    // each model; a name set here is equivalent and does not need `&mut self`.
    let mut dumped: HashSet<String> = HashSet::new();
    for e in &sim.elms {
        if let Some(m) = e.dump_model() {
            if !m.is_empty() {
                let key: String = m.split(' ').take(2).collect::<Vec<_>>().join(" ");
                if dumped.insert(key) {
                    dump.push_str(&m);
                    dump.push('\n');
                }
            }
        }
        dump.push_str(&e.dump());
        dump.push('\n');
    }
    for s in &sim.scopes {
        if let Some(d) = s.dump(&sim.elms) {
            dump.push_str(&d);
            dump.push('\n');
        }
    }
    for adj in &sim.adjustables {
        dump.push_str(&format!("38 {}\n", adjustable_dump(adj)));
    }
    if sim.hint_type != -1 {
        dump.push_str(&format!(
            "h {} {} {}\n",
            sim.hint_type, sim.hint_item1, sim.hint_item2
        ));
    }
    dump
}

fn adjustable_dump(adj: &Adjustable) -> String {
    format!(
        "{} {} {} {} {}",
        adj.elm,
        adj.edit_item,
        adj.min_value,
        adj.max_value,
        crate::models::escape(&adj.slider_text)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_skips_delimiter_runs() {
        let mut t = Tokens::new("  a  b\t\nc  ");
        assert_eq!(t.next().unwrap(), "a");
        assert_eq!(t.next().unwrap(), "b");
        assert_eq!(t.next().unwrap(), "c");
        assert!(t.next().is_none());
        assert!(!t.has_more());
    }

    #[test]
    fn tokenizer_never_returns_empty_tokens() {
        let mut t = Tokens::new("   ");
        assert!(!t.has_more());
        assert_eq!(t.next(), None);
    }

    #[test]
    fn has_more_and_next_agree() {
        let mut t = Tokens::new("one two");
        assert!(t.has_more());
        assert_eq!(t.next().unwrap(), "one");
        assert!(t.has_more());
        assert_eq!(t.next().unwrap(), "two");
        assert!(!t.has_more());
    }

    #[test]
    fn numeric_helpers() {
        let mut t = Tokens::new("12 -3 4.5 1f");
        assert_eq!(t.next_i32(), Some(12));
        assert_eq!(t.next_i32(), Some(-3));
        assert_eq!(t.next_f64(), Some(4.5));
        assert_eq!(t.next_hex_i32(), Some(0x1f));
        let mut t = Tokens::new("x1f 42");
        assert_eq!(t.next_dec_or_hex(), Some(31));
        assert_eq!(t.next_dec_or_hex(), Some(42));
    }

    #[test]
    fn split_lines_handles_crlf_and_missing_final_newline() {
        let l = split_lines(&"a\nb\r\nc".chars().collect::<Vec<_>>());
        assert_eq!(l, vec!["a", "b", "c"]);
        let l = split_lines(&"a\n".chars().collect::<Vec<_>>());
        assert_eq!(l, vec!["a"]);
        let l = split_lines(&"".chars().collect::<Vec<_>>());
        assert!(l.is_empty());
    }

    #[test]
    fn voltage_divider_round_trips() {
        let text = "$ 1 5e-6 10 50 5.0 50 50e-12\nv 0 0 0 64 0 0 40 10 0 0 0.5\nr 0 0 64 0 0 1000\nr 64 0 64 64 0 1000\ng 64 64 64 80 0\n";
        let mut sim = Simulator::new();
        read_circuit(&mut sim, text, 0);
        assert_eq!(sim.elms.len(), 4);
        let d1 = dump_circuit(&sim);
        let mut sim2 = Simulator::new();
        read_circuit(&mut sim2, &d1, 0);
        let d2 = dump_circuit(&sim2);
        assert_eq!(d1, d2);
    }

    #[test]
    fn unknown_dump_types_are_skipped() {
        // Note that the type code is only the first character, so this line
        // is an unknown type 'q', not a two-letter name.
        let text = "$ 1 5e-6 10 50 5.0 50\nqq 9 9 9 9 0 1 2 3\nr 0 0 64 0 0 1000\n";
        let mut sim = Simulator::new();
        read_circuit(&mut sim, text, 0);
        assert_eq!(sim.elms.len(), 1);
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! The example-circuit menu, parsed from the original's `setuplist.txt`.
//!
//! This is a derivative work of CircuitJS1 (Copyright (C) Paul Falstad and
//! Iain Sharp), which is GPL-2.0-or-later.
//!
//! `setuplist.txt` is a flat, indentation-free description of a nested menu:
//!
//! ```text
//! ### first line must be a comment
//! +Basics            a submenu starts here
//! ohms.txt Ohm's Law an entry
//! >lrc.txt LRC       an entry, and the one to open by default
//! -                  the submenu ends here
//! ```
//!
//! The original built GWT `MenuBar`s directly from those lines
//! (`CirSim.processSetupList`); there is no widget toolkit here, so the same
//! walk emits plain data and the front-end decides how to present it. The
//! nesting is flattened into `kind`/`label`/`file` because that is all the
//! frozen binding surface carries — a menu *is* a labelled entry whose file is
//! empty, and the front-end nests by depth. `depth` is therefore included
//! alongside the documented fields, since without it a flat list cannot be
//! rendered as the original's tree.

use crate::json::{num, object, quote};

/// One line of the list, after classification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupEntry {
    /// `"menu"`, `"item"` or `"default"`.
    pub kind: &'static str,
    pub label: String,
    /// Circuit file for an item; empty for a menu.
    pub file: String,
    /// Nesting depth, 0 for entries at the top level.
    pub depth: usize,
}

/// Split into lines the way the original's byte loop did: on `\n`, dropping the
/// terminator, tolerating a missing final terminator.
fn lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        // The original's `new String(b, p, l-1)` keeps everything before the
        // newline, so a trailing empty line yields one empty entry which is
        // then skipped by the `#`/`+`/`-`/` ` tests below.
        out.push(line);
    }
    while out.last().map(|l| l.is_empty()).unwrap_or(false) {
        out.pop();
    }
    out
}

impl SetupEntry {
    /// `{"kind":"item","label":"Ohm's Law","file":"ohms.txt"}`, plus `depth`.
    pub fn json(&self) -> String {
        object(&[
            ("kind", quote(self.kind)),
            ("label", quote(&self.label)),
            ("file", quote(&self.file)),
            ("depth", num(self.depth as f64)),
        ])
    }
}

/// Parse a `setuplist.txt` body.
///
/// Unknown lines (`#`-comments, blank lines and anything without a space) are
/// skipped rather than reported: the file is data shipped beside the
/// application, and a menu that refuses to build because of a stray blank line
/// would be worse than one that quietly omits it.
pub fn parse(text: &str) -> Vec<SetupEntry> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    for line in lines(text) {
        let Some(first) = line.chars().next() else {
            continue;
        };
        match first {
            '#' => continue,
            '+' => {
                out.push(SetupEntry {
                    kind: "menu",
                    label: line[1..].trim_end().to_string(),
                    file: String::new(),
                    depth,
                });
                depth += 1;
            }
            '-' => {
                depth = depth.saturating_sub(1);
            }
            _ => {
                let Some(space) = line.find(' ') else {
                    continue;
                };
                if space == 0 {
                    continue;
                }
                let is_default = first == '>';
                let file = line[if is_default { 1 } else { 0 }..space].to_string();
                let label = line[space + 1..].to_string();
                out.push(SetupEntry {
                    kind: if is_default { "default" } else { "item" },
                    label,
                    file,
                    depth,
                });
            }
        }
    }
    out
}

/// The whole list as a JSON array.
pub fn parse_json(text: &str) -> String {
    let entries = parse(text);
    let body: Vec<String> = entries.iter().map(|e| e.json()).collect();
    format!("[{}]", body.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
### setuplist.txt first line must be a comment
+Basics
ohms.txt Ohm's Law
>lrc.txt LRC Circuit
-
+A/C Circuits
capac.txt Capacitor
";

    #[test]
    fn menus_items_and_the_default_are_classified() {
        let e = parse(SAMPLE);
        let kinds: Vec<(&str, &str)> = e.iter().map(|e| (e.kind, e.label.as_str())).collect();
        assert_eq!(
            kinds,
            vec![
                ("menu", "Basics"),
                ("item", "Ohm's Law"),
                ("default", "LRC Circuit"),
                ("menu", "A/C Circuits"),
                ("item", "Capacitor"),
            ]
        );
        assert_eq!(e[1].file, "ohms.txt");
        assert_eq!(e[2].file, "lrc.txt");
    }

    #[test]
    fn depth_tracks_the_submenu_stack() {
        let e = parse(SAMPLE);
        assert_eq!(e[0].depth, 0);
        assert_eq!(e[1].depth, 1);
        assert_eq!(e[2].depth, 1);
        assert_eq!(e[3].depth, 0);
        assert_eq!(e[4].depth, 1);
    }

    #[test]
    fn a_stray_unbalanced_close_does_not_underflow() {
        // A line whose first character is '-' closes a menu, whatever follows;
        // the original tested only that one character.
        let e = parse("-\n-\n+Basics\nohms.txt Ohm's Law\n");
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].depth, 0);
        assert_eq!(e[1].depth, 1);
    }

    #[test]
    fn comments_blanks_and_unsplittable_lines_are_skipped() {
        let e = parse("# c\n\n\nnospace\n+\n");
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, "menu");
        assert_eq!(e[0].label, "");
    }

    #[test]
    fn crlf_is_tolerated() {
        let e = parse("+Basics\r\nohms.txt Ohm's Law\r\n-\r\n");
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].label, "Basics");
        assert_eq!(e[1].file, "ohms.txt");
        assert_eq!(e[1].label, "Ohm's Law");
    }

    #[test]
    fn json_escapes_and_carries_the_fields() {
        let j = parse_json("+\"quoted\"\nr.txt A B\n");
        assert!(
            j.starts_with("[{\"kind\":\"menu\",\"label\":\"\\\"quoted\\\"\""),
            "{j}"
        );
        assert!(
            j.contains("{\"kind\":\"item\",\"label\":\"A B\",\"file\":\"r.txt\",\"depth\":1}"),
            "{j}"
        );
    }

    /// The real list, when the reference checkout is present. Absent in a
    /// standalone clone, so the test degrades to a skip rather than failing.
    #[test]
    fn the_bundled_list_parses_into_a_sane_menu() {
        let Some(text) = reference_setup_list() else {
            eprintln!("setuplist.txt not found; skipping");
            return;
        };
        let e = parse(&text);
        assert!(e.len() > 100, "only {} entries", e.len());
        assert!(e.iter().any(|e| e.kind == "menu"));
        assert!(e.iter().any(|e| e.kind == "default"));
        assert!(e.iter().filter(|e| e.kind == "item").count() > 50);
        // The heading the file is known to start with.
        assert_eq!(e[0].kind, "menu");
        assert_eq!(e[0].label, "Basics");
        // Every item names a circuit file and a label, and depth never exceeds
        // what the original's six-deep menu stack could hold.
        for entry in &e {
            assert!(entry.depth <= 5, "{entry:?}");
            if entry.kind != "menu" {
                assert!(entry.file.ends_with(".txt"), "{entry:?}");
                assert!(!entry.label.is_empty(), "{entry:?}");
            }
        }
    }

    fn reference_setup_list() -> Option<String> {
        for root in crate::reference_roots() {
            let p = root.join("src/com/lushprojects/circuitjs1/public/setuplist.txt");
            if let Ok(t) = std::fs::read_to_string(&p) {
                return Some(t);
            }
        }
        None
    }
}

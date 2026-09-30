// SPDX-License-Identifier: GPL-2.0-or-later
//! Coverage and health report over the bundled example circuits.
//!
//! ```text
//! cargo run -p circuit-core --example corpus_report
//! ```
//!
//! Prints, for every `.txt` circuit shipped with the original project:
//!
//! * how many element lines the parser recognised versus skipped (a skipped
//!   line means a dump type that has not been ported yet),
//! * whether the circuit analyses and runs without stopping, and
//! * which dump types are still missing, ranked by how many circuits use them.
//!
//! This is the tool used to decide what to port next, so it deliberately reads
//! the circuits with the same code path the simulator uses.

use std::collections::BTreeMap;
use std::path::PathBuf;

use circuit_core::elm::registry;
use circuit_core::parse::read_circuit;
use circuit_core::sim::Simulator;

/// Type codes that are not element lines: options, scopes, models, sliders.
fn is_structural(tint: i32) -> bool {
    matches!(
        tint,
        x if x == '$' as i32
            || x == 'o' as i32
            || x == 'h' as i32
            || x == '!' as i32
            || x == '%' as i32
            || x == '?' as i32
            || x == 'B' as i32
            || x == '.' as i32
    ) || tint == 34
        || tint == 32
        || tint == 38
}

fn reference_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(d) = std::env::var("CIRCUITJS1_DIR") {
        candidates.push(PathBuf::from(d));
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for up in ["../../..", "../../../..", "../.."] {
        candidates.push(manifest.join(up).join("circuitjs1"));
    }
    candidates
        .into_iter()
        .map(|r| r.join("src/com/lushprojects/circuitjs1/public/circuits"))
        .find(|d| d.is_dir())
}

fn main() {
    let Some(dir) = reference_dir() else {
        eprintln!("reference circuit directory not found; set CIRCUITJS1_DIR");
        std::process::exit(2);
    };

    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read circuits dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e == "txt").unwrap_or(false))
        .collect();
    files.sort();

    let mut missing: BTreeMap<i32, (usize, usize)> = BTreeMap::new(); // tint -> (lines, circuits)
    let mut stops: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut ran_clean = 0usize;
    let mut analysed = 0usize;
    let mut skipped_lines = 0usize;
    let mut total_lines = 0usize;
    let mut no_elements: Vec<String> = Vec::new();
    let mut live_voltage = 0usize;

    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let text = std::fs::read_to_string(path).expect("read circuit");

        // Count element lines and which of their types are unported.
        let mut seen_here: Vec<i32> = Vec::new();
        for line in text.lines() {
            let first = match line.split_whitespace().next() {
                Some(t) => t,
                None => continue,
            };
            let mut tint = first.chars().next().unwrap() as i32;
            if first.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(n) = first.parse::<i32>() {
                    tint = n;
                }
            }
            if is_structural(tint) {
                continue;
            }
            total_lines += 1;
            if !registry::is_ported(tint) {
                skipped_lines += 1;
                let e = missing.entry(tint).or_insert((0, 0));
                e.0 += 1;
                if !seen_here.contains(&tint) {
                    seen_here.push(tint);
                }
            }
        }
        for t in seen_here {
            if let Some(e) = missing.get_mut(&t) {
                e.1 += 1;
            }
        }

        let mut sim = Simulator::new();
        read_circuit(&mut sim, &text, 0);
        if sim.elms.is_empty() {
            no_elements.push(name);
            continue;
        }
        analysed += 1;
        sim.analyze_circuit();
        sim.run_circuit(500);

        match &sim.st.stop_message {
            None => {
                ran_clean += 1;
                if sim.st.node_voltages.iter().any(|v| v.abs() > 1e-9) {
                    live_voltage += 1;
                }
            }
            Some(m) => stops.entry(m.clone()).or_default().push(name),
        }
    }

    println!("circuits found           : {}", files.len());
    println!("analysed                 : {analysed}");
    println!(
        "no elements recognised   : {} {:?}",
        no_elements.len(),
        no_elements
    );
    println!("ran clean                : {ran_clean}");
    println!("  of which non-zero volts: {live_voltage}");
    println!(
        "element lines            : {total_lines} ({} skipped, {:.1}% recognised)",
        skipped_lines,
        100.0 * (total_lines - skipped_lines) as f64 / total_lines.max(1) as f64
    );
    println!();
    println!("stops:");
    for (msg, mut names) in stops {
        names.sort();
        println!("  {msg:<40} {:>3}  {}", names.len(), names.join(", "));
    }
    println!();
    println!("unported dump types (lines, circuits):");
    let mut ranked: Vec<_> = missing.into_iter().collect();
    ranked.sort_by(|a, b| b.1 .1.cmp(&a.1 .1).then(b.1 .0.cmp(&a.1 .0)));
    for (tint, (lines, circuits)) in ranked {
        println!(
            "  {:>8}  {:>5} lines  {:>4} circuits",
            registry::type_name(tint),
            lines,
            circuits
        );
    }
}

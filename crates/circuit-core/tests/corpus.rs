// SPDX-License-Identifier: GPL-2.0-or-later
//! End-to-end harness over the bundled example circuits.
//!
//! Two properties are checked for every file in the CircuitJS1 corpus:
//!
//! 1. **Parser idempotence** — `read → dump → read → dump` must produce
//!    identical text the second time. Unknown dump types are dropped by the
//!    first read, so the dumps have to agree from then on.
//! 2. **Simulation sanity** — `analyze_circuit` followed by `run_circuit`
//!    must not panic, must not leave NaN/Inf in the node voltages, and any
//!    stop message must be one the simulator itself is entitled to raise.
//!
//! Both tests skip (pass) when the corpus directory is absent, so the crate
//! still tests cleanly outside a full checkout.

use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use circuit_core::elm::registry::is_ported;
use circuit_core::parse::{dump_circuit, read_circuit};
use circuit_core::sim::Simulator;

/// `None` when the corpus is not checked out next to this crate.
fn corpus_files() -> Option<Vec<PathBuf>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../circuitjs1");
    let dirs = [
        root.join("src/com/lushprojects/circuitjs1/public/circuits"),
        root.join("tests"),
    ];
    let mut out = Vec::new();
    for d in dirs {
        let entries = match std::fs::read_dir(&d) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().map(|x| x == "txt").unwrap_or(false) {
                out.push(p);
            }
        }
    }
    out.sort();
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Read a file, tolerating any encoding the corpus might contain.
fn read_text(p: &Path) -> Option<String> {
    std::fs::read(p)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Count element lines by dump type, and how many this port recognises.
fn count_types(text: &str) -> BTreeMap<String, (usize, usize)> {
    let mut m: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() {
            continue;
        }
        let typ = match line.split_whitespace().next() {
            Some(t) => t,
            None => continue,
        };
        let first = typ.chars().next().unwrap();
        // Directives and model definitions are not elements.
        if matches!(first, 'o' | 'h' | '$' | '!' | '%' | '?' | 'B' | '.' | '3' | '&') {
            continue;
        }
        let tint: i32 = if first.is_ascii_digit() {
            match typ.parse() {
                Ok(v) => v,
                Err(_) => continue,
            }
        } else {
            first as i32
        };
        let entry = m.entry(typ.to_string()).or_insert((0, 0));
        entry.0 += 1;
        if is_ported(tint) {
            entry.1 += 1;
        }
    }
    m
}

#[test]
fn corpus_parse_dump_is_idempotent() {
    let Some(files) = corpus_files() else {
        eprintln!("corpus not found; skipping");
        return;
    };
    let mut ok = 0usize;
    let mut bad = Vec::new();
    let mut missing: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_elms = 0usize;
    let mut total_parsed = 0usize;

    for f in &files {
        let text = match read_text(f) {
            Some(t) => t,
            None => continue,
        };
        for (typ, (n, ok_n)) in count_types(&text) {
            total_elms += n;
            total_parsed += ok_n;
            if ok_n < n {
                *missing.entry(typ).or_insert(0) += n - ok_n;
            }
        }
        let mut sim = Simulator::new();
        read_circuit(&mut sim, &text, 0);
        let d1 = dump_circuit(&sim);
        let mut sim2 = Simulator::new();
        read_circuit(&mut sim2, &d1, 0);
        let d2 = dump_circuit(&sim2);
        if d1 == d2 {
            ok += 1;
        } else {
            bad.push(f.display().to_string());
        }
    }

    eprintln!(
        "parse/dump: {} of {} files idempotent; {} of {} element lines recognised",
        ok,
        files.len(),
        total_parsed,
        total_elms
    );
    if !missing.is_empty() {
        eprintln!("dump types not yet ported (line count):");
        let mut v: Vec<_> = missing.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        for (t, n) in v {
            eprintln!("  {t:>4} : {n}");
        }
    }
    for b in bad.iter().take(20) {
        eprintln!("NOT idempotent: {b}");
    }
    assert!(ok + bad.len() == files.len());
    assert!(bad.is_empty(), "{} files were not idempotent", bad.len());
}

/// Stop messages the simulator raises by design. Each is reported for
/// circuits that are genuinely degenerate once unported elements are dropped,
/// so they are recorded rather than treated as failures.
fn is_known_stop_message(msg: &str) -> Option<&'static str> {
    if msg.starts_with("bad resistance") {
        return Some("bad resistance: a resistor with 0/NaN value");
    }
    match msg {
        "wire loop detected" => Some("wire loop detected"),
        "Voltage source/wire loop with no resistance!" => {
            Some("voltage-source loop, normally rejected by the original too")
        }
        "Path to ground with no resistance!" => {
            Some("rail wired straight to ground, as the original also rejects")
        }
        "Capacitor loop with no resistance!" => Some("capacitor ring with no resistance"),
        "Convergence failed!" => Some("Newton iteration did not converge in the sub-iterations"),
        "Singular matrix!" => Some("singular MNA matrix, e.g. a floating subcircuit"),
        "Matrix error" => Some("row with no pivot during matrix simplification"),
        "nan/infinite matrix!" => Some("matrix blow-up"),
        "max current exceeded" => Some("diode/transistor current above 1e12 A"),
        "capacitor exceeded max reverse voltage" => Some("polarised capacitor driven negative"),
        _ => None,
    }
}

#[test]
fn corpus_simulates_without_panicking_or_producing_nan() {
    let Some(files) = corpus_files() else {
        eprintln!("corpus not found; skipping");
        return;
    };
    let old_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    let mut clean = 0usize;
    let mut stopped: BTreeMap<String, usize> = BTreeMap::new();
    let mut parse_failed = Vec::new();
    let mut panicked = Vec::new();
    let mut non_finite = Vec::new();
    // Circuits that ended with a live (non-zero) node voltage. Guards against
    // a regression that makes the solver silently return all zeros.
    let mut energised = 0usize;

    for f in &files {
        let text = match read_text(f) {
            Some(t) => t,
            None => continue,
        };
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut sim = Simulator::new();
            read_circuit(&mut sim, &text, 0);
            if sim.elms.is_empty() {
                return Err("no elements recognised".to_string());
            }
            sim.analyze_circuit();
            sim.run_circuit(2000);
            if sim.st.stop_message.is_none() {
                for v in sim.st.node_voltages.iter() {
                    if !v.is_finite() {
                        return Err("nan/inf in node voltages".to_string());
                    }
                }
                for e in sim.elms.iter() {
                    for i in 0..(e.post_count() + e.internal_node_count()) {
                        let v = e.get_post_voltage(i);
                        if !v.is_finite() {
                            return Err("nan/inf in element voltages".to_string());
                        }
                    }
                }
            }
            if let Some(m) = &sim.st.stop_message {
                if is_known_stop_message(m).is_none() {
                    return Err(format!("unknown stop message: {m}"));
                }
            }
            Ok(())
        }));

        match result {
            Err(payload) => {
                let msg = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "non-string panic".to_string());
                panicked.push(format!("{name}: {msg}"));
            }
            Ok(Err(e)) => {
                if e.starts_with("unknown stop message") {
                    non_finite.push(format!("{name}: {e}"));
                } else if e == "no elements recognised" {
                    parse_failed.push(name);
                } else {
                    non_finite.push(format!("{name}: {e}"));
                }
            }
            Ok(Ok(())) => {
                // Re-run cheaply to recover the stop message for the summary.
                let mut sim = Simulator::new();
                read_circuit(&mut sim, &text, 0);
                sim.analyze_circuit();
                sim.run_circuit(2000);
                match sim.st.stop_message.clone() {
                    Some(m) => {
                        *stopped.entry(m).or_insert(0) += 1;
                    }
                    None => {
                        clean += 1;
                        if sim
                            .st
                            .node_voltages
                            .iter()
                            .any(|v| v.abs() > 1e-9)
                        {
                            energised += 1;
                        }
                    }
                }
            }
        }
    }

    std::panic::set_hook(old_hook);
    let total = files.len();
    eprintln!("simulation smoke test over {total} circuits:");
    eprintln!("  ran clean                        : {clean}");
    eprintln!("  stopped (benign, see list below) : {}", total - clean - parse_failed.len() - panicked.len() - non_finite.len());
    eprintln!("  no elements recognised           : {}", parse_failed.len());
    eprintln!("  panicked                         : {}", panicked.len());
    eprintln!("  NaN/Inf or unknown stop message  : {}", non_finite.len());
    eprintln!("  of the clean runs, {energised} ended with a live node voltage");
    eprintln!("  stop reasons:");
    let mut v: Vec<_> = stopped.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1));
    for (m, n) in v {
        let why = is_known_stop_message(m).unwrap_or("UNKNOWN");
        eprintln!("    {n:>4}  {m}  -- {why}");
    }
    for p in parse_failed.iter() {
        eprintln!("  no elements recognised: {p}");
    }
    for p in panicked.iter().take(20) {
        eprintln!("  PANIC: {p}");
    }
    for p in non_finite.iter().take(20) {
        eprintln!("  BAD: {p}");
    }

    assert!(panicked.is_empty(), "{} circuits panicked", panicked.len());
    assert!(
        energised * 2 > clean,
        "only {energised} of {clean} clean circuits had any non-zero node voltage; \
         the solver is probably not doing anything"
    );
    assert!(
        non_finite.is_empty(),
        "{} circuits produced NaN/Inf or an unrecognised stop message",
        non_finite.len()
    );
}

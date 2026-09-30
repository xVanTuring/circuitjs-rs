// SPDX-License-Identifier: GPL-2.0-or-later
//! Shared helpers for integration tests.
//!
//! Every test in this directory starts from a small circuit written in the
//! normal CircuitJS1 save format, runs it, and compares node voltages and
//! element currents against values derived *by hand* from circuit theory. The
//! helpers here exist to keep those tests short enough that the physics stays
//! the visible part.
//!
//! ```ignore
//! use harness::*;
//! // 10 V source across two equal resistors: midpoint must be 5 V.
//! let mut c = Circuit::new("\
//! v 0 0 0 64 0 0 40 0 0 0 0.5
//! g 0 0 0 128 0
//! r 0 0 64 0 0 1000
//! r 64 0 64 64 0 1000
//! g 64 64 64 128 0
//! ");
//! c.run_until_settled();
//! assert_close(c.v(64, 0), 5.0, 1e-3, "divider midpoint");
//! ```
//!
//! Note the coordinate convention: a resistor's posts are at `(x, y)` and
//! `(x2, y2)`, and two posts at the same integer coordinate are the *same
//! node*. Node identity is geometric, exactly as in the original simulator.

#![allow(dead_code)] // each test binary uses a different subset

use circuit_core::elm::ElmKind;
use circuit_core::parse::{dump_circuit, read_circuit};
use circuit_core::sim::{Simulator, RC_NO_CENTER};

/// The `$` options line every real save file starts with: dots on, 5 µs max
/// timestep, default speeds, ±5 V colour range, 50 ps minimum timestep.
///
/// Field order is `flags maxTimeStep iterCount currentBar voltageRange powerBar
/// minTimeStep` — seven numbers, the last optional. Real circuit files usually
/// omit it.
pub const DEFAULT_OPTIONS: &str = "$ 1 0.000005 10.20027730826997 50 5 50 0.00000000005";

/// A loaded circuit plus its simulator.
pub struct Circuit {
    pub sim: Simulator,
    /// The text this circuit was built from, for reload tests.
    source: String,
}

impl Circuit {
    /// Build a circuit from element lines, prepending the default options line.
    pub fn new(body: &str) -> Circuit {
        Circuit::with_options(DEFAULT_OPTIONS, body)
    }

    /// Build a circuit with explicit `$` options.
    pub fn with_options(options: &str, body: &str) -> Circuit {
        let text = format!("{options}\n{}", body.trim_start_matches('\n'));
        Circuit::from_text(&text)
    }

    /// Build a circuit from a complete save file.
    pub fn from_text(text: &str) -> Circuit {
        let mut sim = Simulator::new();
        // Analysis is triggered by the first step, but do it eagerly so tests
        // can inspect the node list before running.
        read_circuit(&mut sim, text, RC_NO_CENTER);
        sim.analyze_circuit();
        Circuit {
            sim,
            source: text.to_string(),
        }
    }

    /// The text this circuit was built from.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Serialise the current state.
    pub fn dump(&self) -> String {
        dump_circuit(&self.sim)
    }

    /// Write the dump back into the simulation, as if the user had reloaded it.
    pub fn reload(&mut self) {
        let text = self.dump();
        let mut sim = Simulator::new();
        read_circuit(&mut sim, &text, RC_NO_CENTER);
        sim.analyze_circuit();
        self.sim = sim;
    }

    /// Run `n` outer iterations of the time-stepping loop.
    pub fn run(&mut self, n: u32) {
        self.sim.run_circuit(n);
    }

    /// Run until the simulation clock reaches `t_target` seconds.
    ///
    /// Bounded so a non-converging circuit fails the test rather than hanging.
    pub fn run_until(&mut self, t_target: f64) {
        let max_iters = 20_000_000u32;
        let mut spent = 0u32;
        while self.sim.st.t < t_target {
            let before = self.sim.st.t;
            self.sim.run_circuit(500);
            spent += 500;
            if self.sim.st.stop_message.is_some() {
                return;
            }
            if self.sim.st.t <= before {
                // No progress: either paused or stuck. Give up rather than spin.
                if spent > 100_000 {
                    return;
                }
            }
            if spent > max_iters {
                panic!(
                    "run_until({t_target}) did not reach the target (t = {})",
                    self.sim.st.t
                );
            }
        }
    }

    /// Run long enough for a DC operating point to settle.
    ///
    /// Purely resistive circuits converge on the first step; reactive ones need
    /// several time constants, which is what `seconds` is for.
    pub fn run_for(&mut self, seconds: f64) {
        self.run_until(self.sim.st.t + seconds);
    }

    /// A convenient 20 ms settle, plenty for the small tests here.
    pub fn run_until_settled(&mut self) {
        self.run_for(0.02);
    }

    // ---- node access --------------------------------------------------

    /// Index of the node at a coordinate. Panics with a helpful message when
    /// there is none, which usually means the circuit text has a typo.
    pub fn node_at(&self, x: i32, y: i32) -> usize {
        for (i, n) in self.sim.st.node_list.iter().enumerate() {
            for l in &n.links {
                if self.sim.elms[l.elm].post(l.num) == circuit_core::Point::new(x, y) {
                    return i;
                }
            }
        }
        panic!(
            "no node at ({x}, {y}); check the circuit text for a typo. \
             Known nodes: {:?}",
            self.node_coords()
        );
    }

    /// Every coordinate that carries a node, for diagnostics.
    pub fn node_coords(&self) -> Vec<(i32, i32)> {
        let mut v = Vec::new();
        for n in &self.sim.st.node_list {
            for l in &n.links {
                let p = self.sim.elms[l.elm].post(l.num);
                if !v.contains(&(p.x, p.y)) {
                    v.push((p.x, p.y));
                }
            }
        }
        v.sort();
        v
    }

    /// Voltage of the node at a coordinate (ground reads as 0).
    pub fn v(&self, x: i32, y: i32) -> f64 {
        let n = self.node_at(x, y);
        if n == 0 {
            0.0
        } else {
            self.sim.st.node_voltages[n - 1]
        }
    }

    /// Voltage of a node by index.
    pub fn v_node(&self, n: usize) -> f64 {
        if n == 0 {
            0.0
        } else {
            self.sim.st.node_voltages[n - 1]
        }
    }

    /// Voltage difference across an element (post 0 minus post 1).
    pub fn v_diff(&self, elm: usize) -> f64 {
        self.sim.elms[elm].get_voltage_diff()
    }

    /// Current through an element.
    pub fn current(&self, elm: usize) -> f64 {
        self.sim.elms[elm].get_current()
    }

    /// Power dissipated by an element.
    pub fn power(&self, elm: usize) -> f64 {
        self.sim.elms[elm].get_power()
    }

    // ---- element access -----------------------------------------------

    /// Index of the first element of a kind.
    pub fn elm(&self, kind: ElmKind) -> usize {
        self.elms(kind)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("no element of kind {kind:?} present"))
    }

    /// Indices of every element of a kind, in document order.
    pub fn elms(&self, kind: ElmKind) -> Vec<usize> {
        (0..self.sim.elms.len())
            .filter(|&i| circuit_core::elm::is_a(self.sim.elms[i].kind(), kind))
            .collect()
    }

    /// Number of elements of a kind.
    pub fn count(&self, kind: ElmKind) -> usize {
        self.elms(kind).len()
    }

    /// Value of an element's scope reading, e.g. `VAL_VOLTAGE`.
    pub fn scope_value(&self, elm: usize, value: i32) -> f64 {
        self.sim.elms[elm].get_scope_value(value)
    }

    // ---- assertions ---------------------------------------------------

    /// Panic if the simulator reported a problem.
    pub fn assert_no_stop(&self) {
        if let Some(m) = &self.sim.st.stop_message {
            panic!("simulator stopped: {m}");
        }
    }

    /// Panic if any solved voltage is not finite.
    pub fn assert_finite(&self) {
        for (i, v) in self.sim.st.node_voltages.iter().enumerate() {
            assert!(
                v.is_finite(),
                "node {i} voltage is {v}; all voltages = {:?}",
                self.sim.st.node_voltages
            );
        }
    }

    /// The common case: no stop, all finite.
    pub fn assert_clean(&self) {
        self.assert_no_stop();
        self.assert_finite();
    }

    /// Assert that two nearby nodes are at the same potential (within `tol`),
    /// which is how a wire is normally checked.
    pub fn assert_same_potential(&self, a: (i32, i32), b: (i32, i32), tol: f64) {
        let (va, vb) = (self.v(a.0, a.1), self.v(b.0, b.1));
        assert!(
            (va - vb).abs() <= tol,
            "expected {a:?} and {b:?} at the same potential, got {va} and {vb}"
        );
    }
}

/// Relative comparison with a clear failure message.
#[track_caller]
pub fn assert_close(actual: f64, expected: f64, rel_tol: f64, what: &str) {
    let denom = expected.abs().max(1e-30);
    let err = (actual - expected).abs() / denom;
    assert!(
        err <= rel_tol,
        "{what}: expected {expected} (rel tol {rel_tol}), got {actual} \
         (relative error {err:e})"
    );
}

/// Absolute comparison, for values near zero.
#[track_caller]
pub fn assert_abs(actual: f64, expected: f64, abs_tol: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= abs_tol,
        "{what}: expected {expected} ± {abs_tol}, got {actual}"
    );
}

/// Assert a value is within a range, reporting both bounds on failure.
#[track_caller]
pub fn assert_between(actual: f64, lo: f64, hi: f64, what: &str) {
    assert!(
        (lo..=hi).contains(&actual),
        "{what}: expected {lo}..={hi}, got {actual}"
    );
}

/// Sum of currents leaving each node must be ~0 (Kirchhoff's current law).
///
/// This checks the solver's output against the fundamental conservation law
/// rather than against a hand-computed answer, so it catches errors that a
/// single-node spot check would miss.
pub fn kcl_residual(c: &Circuit) -> Vec<(usize, f64)> {
    let n_nodes = c.sim.st.node_list.len();
    let mut sums = vec![0.0f64; n_nodes];
    for i in 0..c.sim.elms.len() {
        let e = &c.sim.elms[i];
        for p in 0..e.connection_node_count() {
            let n = e.connection_node(p);
            if n <= 0 || n as usize >= n_nodes {
                continue;
            }
            // `get_current_into_node` returns the current the element pushes
            // into node `p`; the node's total must be zero.
            sums[n as usize] += e.get_current_into_node(p);
        }
    }
    sums.into_iter().enumerate().skip(1).collect()
}

/// Largest absolute KCL residual over all non-ground nodes.
pub fn max_kcl_residual(c: &Circuit) -> f64 {
    kcl_residual(c)
        .into_iter()
        .map(|(_, v)| v.abs())
        .fold(0.0, f64::max)
}

// ---------------------------------------------------------------------------
// Text builders
//
// Writing the save format out by hand is how a typo becomes a passing test on
// the wrong circuit. These builders produce exactly the syntax the original
// writes, so a composition test reads as its schematic. `a` is always post 0
// (the first coordinate pair) and `b` post 1, and for the sources post 1 is the
// positive terminal — the convention `physics.rs` confirms.
// ---------------------------------------------------------------------------

/// `w x1 y1 x2 y2 0`
pub fn wire(a: (i32, i32), b: (i32, i32)) -> String {
    format!("w {} {} {} {} 0", a.0, a.1, b.0, b.1)
}

/// `r x1 y1 x2 y2 0 R`
pub fn res(a: (i32, i32), b: (i32, i32), ohms: f64) -> String {
    format!("r {} {} {} {} 0 {}", a.0, a.1, b.0, b.1, ohms)
}

/// `g x y x y 0` — a ground symbol whose connection post is at `p`.
pub fn gnd(p: (i32, i32)) -> String {
    format!("g {} {} {} {} 0", p.0, p.1, p.0, p.1)
}

/// A DC voltage source, `v ... 0 40 V 0 0 0.5`: post 1 is `V` above post 0.
pub fn vsrc(a: (i32, i32), b: (i32, i32), volts: f64) -> String {
    format!("v {} {} {} {} 0 0 40 {} 0 0 0.5", a.0, a.1, b.0, b.1, volts)
}

/// A sine voltage source: post 1 is `amp * sin(2*pi*freq*t)` above post 0.
pub fn acsrc(a: (i32, i32), b: (i32, i32), freq: f64, amp: f64) -> String {
    format!(
        "v {} {} {} {} 0 1 {} {} 0 0 0.5",
        a.0, a.1, b.0, b.1, freq, amp
    )
}

/// A square-wave voltage source: waveform 2, swinging +-`amp` about zero.
pub fn sqsrc(a: (i32, i32), b: (i32, i32), freq: f64, amp: f64) -> String {
    format!(
        "v {} {} {} {} 0 2 {} {} 0 0 0.5",
        a.0, a.1, b.0, b.1, freq, amp
    )
}

/// `i x1 y1 x2 y2 0 I` — a DC current source.
///
/// The current is driven *out of* post 0 and into post 1 through the external
/// circuit, so a source whose post 1 is grounded pushes `I` into post 0's node.
pub fn isrc(a: (i32, i32), b: (i32, i32), amps: f64) -> String {
    format!("i {} {} {} {} 0 {}", a.0, a.1, b.0, b.1, amps)
}

/// `c x1 y1 x2 y2 0 C 0 0` — a capacitor starting uncharged.
pub fn cap(a: (i32, i32), b: (i32, i32), farads: f64) -> String {
    format!("c {} {} {} {} 0 {} 0 0", a.0, a.1, b.0, b.1, farads)
}

/// A capacitor that starts (and resets) charged to `v0` across its posts.
///
/// The second field is the live `voltdiff`, the third the reset value; both are
/// set so the initial state survives whichever one the simulator consults.
pub fn cap_charged(a: (i32, i32), b: (i32, i32), farads: f64, v0: f64) -> String {
    format!(
        "c {} {} {} {} 0 {} {} {}",
        a.0, a.1, b.0, b.1, farads, v0, v0
    )
}

/// `l x1 y1 x2 y2 0 L 0` — an inductor starting with no current.
pub fn ind(a: (i32, i32), b: (i32, i32), henries: f64) -> String {
    format!("l {} {} {} {} 0 {} 0", a.0, a.1, b.0, b.1, henries)
}

/// `d x1 y1 x2 y2 2 model` — a diode anode at post 0, cathode at post 1.
pub fn diode(a: (i32, i32), b: (i32, i32), model: &str) -> String {
    format!("d {} {} {} {} 2 {}", a.0, a.1, b.0, b.1, model)
}

/// Join element lines with newlines, as a save file's body.
pub fn join(parts: &[String]) -> String {
    parts.join("\n")
}

/// The post coordinates of a one-element circuit, in post order.
///
/// Reading them back from the registry is how a test attaches to an element
/// whose pin geometry is the registry's business, not the test's.
pub fn posts(line: &str) -> Vec<(i32, i32)> {
    let c = Circuit::new(line);
    let e = c
        .sim
        .elms
        .first()
        .unwrap_or_else(|| panic!("no element parsed from {line:?}"));
    (0..e.post_count())
        .map(|i| {
            let p = e.post(i);
            (p.x, p.y)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Waveform sampling
// ---------------------------------------------------------------------------

/// Summary of a node voltage sampled once per timestep over a window.
#[derive(Clone, Copy, Debug)]
pub struct Trace {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    /// The last sample, which is the value at the end of the window.
    pub last: f64,
    pub steps: u32,
}

impl Trace {
    pub fn peak_to_peak(&self) -> f64 {
        self.max - self.min
    }
}

/// Run one outer iteration (= one timestep) at a time, sampling a node after
/// each, and summarise the window.
///
/// Sampling per step rather than per `run_until` matters for AC work: the
/// window's extremes are what an RMS/peak derivation is checked against, and
/// `run_until` only guarantees the clock reached the target.
pub fn trace_node(c: &mut Circuit, x: i32, y: i32, steps: u32) -> Trace {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0;
    let mut last = 0.0;
    for _ in 0..steps {
        c.run(1);
        let v = c.v(x, y);
        min = min.min(v);
        max = max.max(v);
        sum += v;
        last = v;
    }
    Trace {
        min,
        max,
        mean: sum / steps.max(1) as f64,
        last,
        steps,
    }
}

/// Advance `steps` timesteps without sampling.
pub fn steps(c: &mut Circuit, n: u32) {
    c.run(n);
}

/// What a 16×2 character LCD element shows, as two 16-character lines.
/// Shared by the display tests and the boards that drive one.
pub fn panel(c: &Circuit, elm: usize) -> Vec<String> {
    let mut info = vec![String::new(); 8];
    c.sim.elms[elm].get_info(&mut info);
    // `get_info` puts the two lines in rows 3 and 4, bracketed.
    vec![
        info[3]
            .trim_matches(|ch| ch == '[' || ch == ']')
            .to_string(),
        info[4]
            .trim_matches(|ch| ch == '[' || ch == ']')
            .to_string(),
    ]
}

/// The hand-built circuits shared by `composition.rs` and `invariants.rs`.
///
/// `composition.rs` checks their physics; `invariants.rs` uses the same texts
/// to check the serialiser round-trip and determinism on circuits that are not
/// just the bundled corpus. They are the same topologies, with the same
/// coordinates, as the composition tests.
pub fn fixture_circuits() -> Vec<(&'static str, String)> {
    vec![
        (
            "series_divider",
            join(&[
                vsrc((0, 64), (0, 0), 10.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                res((16, 32), (16, 64), 3000.0),
                gnd((16, 64)),
            ]),
        ),
        (
            "parallel_resistors",
            join(&[
                vsrc((0, 64), (0, 0), 10.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                wire((16, 0), (48, 0)),
                res((16, 0), (16, 64), 1000.0),
                res((48, 0), (48, 64), 2000.0),
                gnd((16, 64)),
                gnd((48, 64)),
            ]),
        ),
        (
            "loaded_divider",
            join(&[
                vsrc((0, 64), (0, 0), 12.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                res((16, 32), (16, 64), 2000.0),
                gnd((16, 64)),
                wire((16, 32), (48, 32)),
                res((48, 32), (48, 64), 2000.0),
                gnd((48, 64)),
            ]),
        ),
        (
            "split_node",
            join(&[
                vsrc((0, 64), (0, 0), 12.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                wire((16, 32), (48, 32)),
                wire((48, 32), (80, 32)),
                res((48, 32), (48, 64), 2000.0),
                res((80, 32), (80, 64), 3000.0),
                gnd((48, 64)),
                gnd((80, 64)),
            ]),
        ),
        (
            "thevenin_network",
            join(&[
                vsrc((0, 64), (0, 0), 12.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                res((16, 32), (16, 64), 2000.0),
                gnd((16, 64)),
                wire((16, 32), (48, 32)),
                res((48, 32), (48, 64), 1000.0),
                gnd((48, 64)),
            ]),
        ),
        (
            "norton_network",
            join(&[
                wire((48, 32), (16, 32)),
                res((16, 32), (16, 64), 2000.0 / 3.0),
                gnd((16, 64)),
                isrc((16, 64), (16, 32), 12e-3),
                res((48, 32), (48, 64), 2000.0),
                gnd((48, 64)),
            ]),
        ),
        (
            "current_source_split",
            join(&[
                isrc((16, 64), (16, 0), 3e-3),
                wire((16, 0), (48, 0)),
                res((16, 0), (16, 64), 1000.0),
                res((48, 0), (48, 64), 2000.0),
                gnd((16, 64)),
                gnd((48, 64)),
            ]),
        ),
        (
            "superposition",
            join(&[
                vsrc((0, 64), (0, 0), 10.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                wire((16, 32), (48, 32)),
                res((48, 0), (48, 32), 1000.0),
                vsrc((48, 64), (48, 0), 4.0),
                gnd((48, 64)),
                wire((48, 32), (80, 32)),
                res((80, 32), (80, 64), 1000.0),
                gnd((80, 64)),
            ]),
        ),
        (
            "rc_charge",
            join(&[
                vsrc((0, 64), (0, 0), 10.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                cap((16, 32), (16, 64), 1e-6),
                gnd((16, 64)),
            ]),
        ),
        (
            "rc_discharge",
            join(&[
                gnd((16, 64)),
                cap_charged((16, 0), (16, 64), 1e-6, 8.0),
                res((16, 0), (16, 64), 1000.0),
            ]),
        ),
        (
            "parallel_capacitors",
            join(&[
                vsrc((0, 64), (0, 0), 6.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                wire((16, 32), (48, 32)),
                cap((16, 32), (16, 64), 1e-6),
                cap((48, 32), (48, 64), 3e-6),
                gnd((16, 64)),
                gnd((48, 64)),
            ]),
        ),
        (
            "rl_step",
            join(&[
                vsrc((0, 64), (0, 0), 5.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 100.0),
                ind((16, 32), (16, 64), 10e-3),
                gnd((16, 64)),
            ]),
        ),
        (
            "series_inductors",
            join(&[
                vsrc((0, 64), (0, 0), 4.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 16), 100.0),
                ind((16, 16), (16, 32), 10e-3),
                ind((16, 32), (16, 48), 30e-3),
                gnd((16, 48)),
            ]),
        ),
        (
            "lc_tank",
            join(&[
                gnd((16, 64)),
                cap_charged((16, 0), (16, 64), 1e-6, 10.0),
                ind((16, 0), (16, 64), 10e-3),
            ]),
        ),
        (
            "series_rlc",
            join(&[
                vsrc((0, 64), (0, 0), 10.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 16), 100.0),
                ind((16, 16), (16, 32), 10e-3),
                cap((16, 32), (16, 64), 1e-6),
                gnd((16, 64)),
            ]),
        ),
        (
            "parallel_tank",
            join(&[
                acsrc((0, 64), (0, 0), 1000.0, 1.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                wire((16, 32), (48, 32)),
                res((48, 32), (48, 64), 10_000.0),
                ind((48, 32), (48, 64), 10e-3),
                cap(
                    (48, 32),
                    (48, 64),
                    1.0 / (4.0 * std::f64::consts::PI.powi(2) * 1e6 * 10e-3),
                ),
                gnd((48, 64)),
            ]),
        ),
        (
            "rc_low_pass",
            join(&[
                acsrc((0, 64), (0, 0), 1000.0, 1.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                cap((16, 32), (16, 64), 1.5915494309189535e-7),
                gnd((16, 64)),
            ]),
        ),
        (
            "cr_high_pass",
            join(&[
                acsrc((0, 64), (0, 0), 1000.0, 1.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                cap((16, 0), (16, 32), 1.5915494309189535e-7),
                res((16, 32), (16, 64), 1000.0),
                gnd((16, 64)),
            ]),
        ),
        (
            "rl_filter",
            join(&[
                acsrc((0, 64), (0, 0), 1000.0, 1.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 100.0),
                ind(
                    (16, 32),
                    (16, 64),
                    100.0 / (2.0 * std::f64::consts::PI * 1000.0),
                ),
                gnd((16, 64)),
            ]),
        ),
        (
            "diode_forward",
            join(&[
                vsrc((0, 64), (0, 0), 5.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                diode((16, 32), (16, 64), "default"),
                gnd((16, 64)),
            ]),
        ),
        (
            "two_diodes_series",
            join(&[
                vsrc((0, 64), (0, 0), 5.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                diode((16, 32), (16, 48), "default"),
                diode((16, 48), (16, 64), "default"),
                gnd((16, 64)),
            ]),
        ),
        (
            "half_wave_rectifier",
            join(&[
                acsrc((0, 64), (0, 0), 1000.0, 10.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                diode((16, 0), (16, 32), "default"),
                res((16, 32), (16, 64), 1000.0),
                gnd((16, 64)),
            ]),
        ),
        (
            "diode_clamp",
            join(&[
                vsrc((0, 64), (0, 0), 5.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                diode((16, 32), (16, 64), "default"),
                gnd((16, 64)),
            ]),
        ),
        (
            "led_forward",
            join(&[
                vsrc((0, 64), (0, 0), 5.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                "162 16 32 16 64 2 default-led 1 0 0 0.01".to_string(),
                gnd((16, 64)),
            ]),
        ),
        (
            "common_emitter",
            join(&[
                vsrc((0, 64), (0, 0), 12.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                wire((16, 0), (48, 0)),
                res((16, 0), (16, 32), 100e3),
                res((48, 0), (48, 16), 2000.0),
                wire((16, 32), (80, 32)),
                res((64, 32), (64, 64), 20e3),
                wire((64, 32), (80, 32)),
                gnd((64, 64)),
                "t 80 32 144 32 0 1 0 0 100 default".to_string(),
                wire((48, 16), (144, 16)),
                res((144, 48), (144, 64), 1000.0),
                gnd((144, 64)),
            ]),
        ),
        (
            "emitter_follower",
            join(&[
                vsrc((0, 64), (0, 0), 10.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 10_000.0),
                wire((16, 32), (80, 32)),
                res((64, 32), (64, 64), 10_000.0),
                wire((64, 32), (80, 32)),
                gnd((64, 64)),
                "t 80 32 144 32 0 1 0 0 100 default".to_string(),
                wire((144, 16), (96, 16)),
                wire((96, 16), (16, 0)),
                res((144, 48), (144, 64), 1000.0),
                gnd((144, 64)),
            ]),
        ),
        (
            "current_mirror",
            join(&[
                vsrc((0, 64), (0, 0), 5.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                wire((16, 0), (48, 0)),
                wire((48, 0), (208, 0)),
                res((16, 0), (16, 32), 4300.0),
                wire((16, 32), (48, 32)),
                wire((48, 32), (48, 16)),
                wire((48, 16), (112, 16)),
                "t 48 32 112 32 0 1 0 0 100 default".to_string(),
                wire((48, 32), (144, 32)),
                "t 144 32 208 32 0 1 0 0 100 default".to_string(),
                res((208, 0), (208, 16), 2000.0),
                gnd((112, 48)),
                gnd((208, 48)),
            ]),
        ),
        (
            "differential_pair",
            join(&[
                vsrc((0, 64), (0, 0), 5.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                wire((16, 0), (48, 0)),
                res((16, 0), (16, 16), 1000.0),
                res((48, 0), (48, 16), 1000.0),
                "t 96 32 160 32 0 1 0 0 100 default".to_string(),
                "t 224 32 288 32 0 1 0 0 100 default".to_string(),
                wire((16, 16), (160, 16)),
                wire((48, 16), (288, 16)),
                vsrc((48, 64), (48, 32), 0.01),
                gnd((48, 64)),
                wire((48, 32), (96, 32)),
                vsrc((192, 64), (192, 32), -0.01),
                gnd((192, 64)),
                wire((192, 32), (224, 32)),
                wire((160, 48), (224, 48)),
                wire((224, 48), (288, 48)),
                isrc((224, 48), (224, 80), 2e-3),
                gnd((224, 80)),
            ]),
        ),
        (
            "mosfet_bias",
            join(&[
                vsrc((0, 64), (0, 0), 5.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 16), 20.0),
                "f 80 32 144 32 32 1.5 0.02".to_string(),
                wire((16, 16), (144, 16)),
                gnd((144, 48)),
                vsrc((80, 64), (80, 32), 4.0),
                gnd((80, 64)),
            ]),
        ),
        (
            "inverting_amp",
            join(&[
                vsrc((0, 0), (0, 48), 1.0),
                gnd((0, 0)),
                res((0, 48), (48, 48), 1000.0),
                wire((48, 48), (96, 48)),
                "a 96 64 176 64 0".to_string(),
                gnd((96, 80)),
                res((48, 48), (48, 96), 10_000.0),
                wire((48, 96), (176, 96)),
                wire((176, 96), (176, 64)),
            ]),
        ),
        (
            "summing_amp",
            join(&[
                vsrc((0, 0), (0, 48), 1.0),
                gnd((0, 0)),
                res((0, 48), (48, 48), 10_000.0),
                vsrc((0, 96), (0, 128), 2.0),
                gnd((0, 96)),
                res((0, 128), (48, 48), 10_000.0),
                wire((48, 48), (96, 48)),
                "a 96 64 176 64 0".to_string(),
                gnd((96, 80)),
                res((48, 48), (48, 96), 10_000.0),
                wire((48, 96), (176, 96)),
                wire((176, 96), (176, 64)),
            ]),
        ),
        (
            "and_or_chain",
            join(&[
                "150 0 0 64 0 0 2 0 5".to_string(),
                "152 64 0 128 0 0 2 0 5".to_string(),
                wire((64, 0), (64, 16)),
                "L 0 16 0 16 0 1 false 5 0".to_string(),
                "L 0 -16 0 -16 0 1 false 5 0".to_string(),
                "L 64 -16 64 -16 0 0 false 5 0".to_string(),
                gnd((-64, -64)),
            ]),
        ),
        (
            "flip_flop_divider",
            join(&[
                "155 100 100 116 100 0 0".to_string(),
                wire((196, 164), (100, 100)),
                "R 100 132 100 132 0 0 40 0 0 0 0.5".to_string(),
                gnd((-64, -64)),
            ]),
        ),
        (
            "counter_three_bit",
            join(&[
                "164 100 100 116 100 0 3 0 0 0 0 false 0".to_string(),
                "R 100 100 100 100 0 0 40 0 0 0 0.5".to_string(),
                "R 100 164 100 164 0 0 40 0 0 0 0.5".to_string(),
                gnd((-64, -64)),
            ]),
        ),
        (
            "changeover_switch",
            join(&[
                "S 0 0 64 0 0 0 false 0 2".to_string(),
                vsrc((64, 0), (64, -16), 5.0),
                gnd((64, 0)),
                vsrc((64, 32), (64, 16), 2.0),
                gnd((64, 32)),
                res((0, 0), (0, 64), 1000.0),
                gnd((0, 64)),
            ]),
        ),
        (
            "series_switch",
            join(&[
                vsrc((0, 64), (0, 0), 9.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                "s 16 0 48 0 0 0 false".to_string(),
                res((48, 0), (48, 64), 1000.0),
                gnd((48, 64)),
            ]),
        ),
        (
            "relay_contact",
            join(&[
                "178 200 64 280 64 0 1 0.02 0 0.05 1e6 0.02 20".to_string(),
                vsrc((160, 96), (160, 112), 5.0),
                gnd((160, 112)),
                wire((160, 96), (200, 96)),
                wire((160, 112), (200, 112)),
                res((200, 64), (200, 32), 1000.0),
                gnd((200, 32)),
                vsrc((240, 80), (240, 48), 5.0),
                gnd((240, 80)),
                vsrc((280, 112), (280, 80), 2.0),
                gnd((280, 112)),
            ]),
        ),
        (
            "ammeter_branch",
            join(&[
                vsrc((0, 64), (0, 0), 10.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                wire((16, 0), (48, 0)),
                res((16, 0), (16, 32), 1000.0),
                "370 16 32 16 64 1 0 0".to_string(),
                gnd((16, 64)),
                res((48, 0), (48, 64), 2000.0),
                gnd((48, 64)),
            ]),
        ),
        (
            "test_point",
            join(&[
                "v 0 0 0 32 0 1 1000 1 0 0 0.5".to_string(),
                gnd((0, 0)),
                "368 0 32 0 64 0 1".to_string(),
            ]),
        ),
        (
            "wire_chain",
            join(&[
                vsrc((0, 64), (0, 0), 4.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                wire((16, 0), (32, 0)),
                wire((32, 0), (48, 0)),
                res((48, 0), (48, 64), 1000.0),
                gnd((48, 64)),
            ]),
        ),
        (
            "t_junction",
            join(&[
                vsrc((0, 64), (0, 0), 6.0),
                gnd((0, 64)),
                wire((0, 0), (32, 0)),
                wire((32, 0), (64, 0)),
                wire((32, 0), (32, 32)),
                res((32, 32), (32, 64), 1000.0),
                gnd((32, 64)),
            ]),
        ),
        (
            "labelled_node",
            join(&[
                vsrc((0, 64), (0, 0), 7.0),
                gnd((0, 64)),
                "207 0 0 0 0 4 VCC".to_string(),
                wire((96, 0), (96, 32)),
                res((96, 32), (96, 64), 1000.0),
                gnd((96, 64)),
                "207 96 0 96 0 4 VCC".to_string(),
            ]),
        ),
        (
            "ground_symbols",
            join(&[
                vsrc((0, 64), (0, 0), 12.0),
                gnd((0, 64)),
                wire((0, 0), (16, 0)),
                res((16, 0), (16, 32), 1000.0),
                res((16, 32), (16, 64), 1000.0),
                gnd((16, 64)),
            ]),
        ),
    ]
}

/// Integrate `sum(V_i * I_i)` over `n` timesteps for the given element indices.
///
/// Returns the total energy in joules, using each element's own
/// [`circuit_core::elm::Elm::get_power`] and the simulator's current timestep.
/// The sign convention is the element's (`get_power` is positive when the
/// element dissipates), so a source's contribution comes out negative and
/// balances the dissipated energy.
pub fn integrate_power(c: &mut Circuit, elms: &[usize], n: u32) -> f64 {
    let mut e = 0.0;
    for _ in 0..n {
        c.run(1);
        let dt = c.sim.st.time_step;
        for &i in elms {
            e += c.power(i) * dt;
        }
    }
    e
}

/// Read every `.txt` file in the first candidate directory that exists.
///
/// Paths are resolved from `CARGO_MANIFEST_DIR` rather than the process working
/// directory, because `cargo test` runs each target from the crate root while a
/// bare `cargo test -p circuit-core` from the workspace root would otherwise
/// resolve differently.
fn read_txt_dir(candidates: &[std::path::PathBuf]) -> Vec<(String, String)> {
    for dir in candidates {
        if !dir.is_dir() {
            continue;
        }
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|e| e == "txt").unwrap_or(false))
            .collect();
        files.sort();
        let mut out = Vec::new();
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            if let Ok(text) = std::fs::read_to_string(&f) {
                out.push((name, text));
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    Vec::new()
}

/// Candidate locations of the original project's data directories.
///
/// `CIRCUITJS1_DIR` overrides everything, which is useful when the Java
/// reference checkout lives somewhere else.
fn reference_roots() -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    if let Ok(dir) = std::env::var("CIRCUITJS1_DIR") {
        v.push(std::path::PathBuf::from(dir));
    }
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // <repo>/crates/circuit-core -> <repo> is three levels up, and the Java
    // checkout is a sibling of the Rust workspace.
    for up in ["../../..", "../../../..", "../.."] {
        v.push(manifest.join(up).join("circuitjs1"));
    }
    v
}

/// Every circuit file bundled with the original project, as `(name, text)`.
///
/// Returns an empty vector when the reference checkout is absent, so the suite
/// still runs in a standalone clone of the Rust port.
pub fn bundled_circuits() -> Vec<(String, String)> {
    let dirs = reference_roots()
        .into_iter()
        .map(|r| r.join("src/com/lushprojects/circuitjs1/public/circuits"))
        .collect::<Vec<_>>();
    read_txt_dir(&dirs)
}

/// The hand-written regression circuits in the original's `tests/` directory.
pub fn reference_test_circuits() -> Vec<(String, String)> {
    let dirs = reference_roots()
        .into_iter()
        .map(|r| r.join("tests"))
        .collect::<Vec<_>>();
    read_txt_dir(&dirs)
}

/// The example-circuit menu index shipped with the original.
pub fn setup_list_text() -> Option<String> {
    for r in reference_roots() {
        let p = r.join("src/com/lushprojects/circuitjs1/public/setuplist.txt");
        if let Ok(t) = std::fs::read_to_string(&p) {
            return Some(t);
        }
    }
    None
}

/// The locale catalogues shipped with the original, as `(lang, text)`.
pub fn locale_files() -> Vec<(String, String)> {
    for r in reference_roots() {
        let dir = r.join("src/com/lushprojects/circuitjs1/public");
        if !dir.is_dir() {
            continue;
        }
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("locale_") && n.ends_with(".txt"))
                    .unwrap_or(false)
            })
            .collect();
        files.sort();
        if files.is_empty() {
            continue;
        }
        return files
            .into_iter()
            .map(|f| {
                let name = f
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .trim_start_matches("locale_")
                    .trim_end_matches(".txt")
                    .to_string();
                (name, std::fs::read_to_string(&f).unwrap_or_default())
            })
            .collect();
    }
    Vec::new()
}

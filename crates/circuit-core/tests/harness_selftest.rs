// SPDX-License-Identifier: GPL-2.0-or-later
//! Self-test for the test harness.
//!
//! A bug in `harness` would silently weaken every other test in this
//! directory, so the helpers are checked against circuits whose answers are
//! known independently.

mod harness;

use circuit_core::elm::ElmKind;
use harness::*;

/// Shared fixture: 10 V source, two 1 kΩ resistors in series, ground at the
/// bottom. Midpoint is 5 V and the loop current is 5 mA.
const DIVIDER: &str = "\
v 0 48 0 0 0 0 40 10 0 0 0.5
g 0 48 0 64 0
w 0 0 48 0 0
r 48 0 48 32 0 1000
r 48 32 48 48 0 1000
w 48 48 0 48 0
";

#[test]
fn harness_finds_nodes_and_voltages() {
    let mut c = Circuit::new(DIVIDER);
    c.run(10);
    c.assert_clean();

    assert_close(c.v(48, 0), 10.0, 1e-6, "top rail");
    assert_close(c.v(48, 32), 5.0, 1e-4, "midpoint");
    assert_close(c.v(0, 48), 0.0, 1e-9, "ground");

    // Node 0 is the implicit reference the analyser creates for grounding;
    // the ground symbol's own post is a *different* node, tied to the
    // reference by a 0 V source (see GroundElm.stamp). Reproducing that
    // structure matters, so assert it explicitly.
    assert_eq!(c.v_node(0), 0.0);
    let gnd_node = c.node_at(0, 48);
    assert_ne!(gnd_node, 0, "the ground symbol should not own node 0");
    assert_close(c.v_node(gnd_node), 0.0, 1e-9, "ground symbol node");

    // The two wires tie the source terminal and the top of the divider together.
    assert_eq!(c.node_at(0, 0), c.node_at(48, 0));
}

#[test]
fn harness_reports_the_loop_current() {
    let mut c = Circuit::new(DIVIDER);
    c.run(10);
    let r_top = c.elms(ElmKind::Resistor)[0];
    assert_close(c.current(r_top), 5e-3, 1e-3, "loop current");
    // I²R for each resistor: 5 mA through 1 kΩ is 25 mW.
    assert_close(c.power(r_top), 25e-3, 1e-3, "resistor power");
}

#[test]
fn kcl_holds_across_the_divider() {
    let mut c = Circuit::new(DIVIDER);
    c.run(10);
    // Currents are only exactly consistent once wire currents have been
    // propagated, which happens at the end of a step.
    c.sim.calc_wire_currents();
    let residual = max_kcl_residual(&c);
    assert!(
        residual < 1e-6,
        "Kirchhoff's current law residual is {residual} A; per-node: {:?}",
        kcl_residual(&c)
    );
}

#[test]
fn run_until_advances_the_clock() {
    let mut c = Circuit::new(DIVIDER);
    assert_eq!(c.sim.st.t, 0.0);
    c.run_until(1e-3);
    assert!(
        c.sim.st.t >= 1e-3,
        "clock should reach 1 ms, got {}",
        c.sim.st.t
    );
    // The midpoint must not drift once the circuit is at its operating point.
    assert_close(c.v(48, 32), 5.0, 1e-4, "midpoint after 1 ms");
}

#[test]
fn reload_reproduces_the_same_operating_point() {
    let mut c = Circuit::new(DIVIDER);
    c.run(10);
    let before = (c.v(48, 0), c.v(48, 32));

    c.reload();
    // A reload starts from t = 0 with capacitors discharged, so re-settle.
    c.run(10);
    let after = (c.v(48, 0), c.v(48, 32));

    assert_close(after.0, before.0, 1e-6, "top rail after reload");
    assert_close(after.1, before.1, 1e-4, "midpoint after reload");
}

#[test]
fn node_lookup_reports_a_useful_error() {
    // The panic message is part of the harness's contract: a mistyped circuit
    // should be diagnosable from the failure alone.
    let err = std::panic::catch_unwind(|| {
        let c = Circuit::new(DIVIDER);
        c.v(999, 999)
    })
    .unwrap_err();
    let msg = err
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_else(|| "<non-string panic>".to_string());
    assert!(msg.contains("no node at (999, 999)"), "{msg}");
    assert!(msg.contains("Known nodes"), "{msg}");
}

#[test]
fn bundled_circuits_are_visible_to_the_harness() {
    let all = bundled_circuits();
    if all.is_empty() {
        // Standalone clone of the Rust port: nothing to check.
        return;
    }
    assert!(
        all.len() > 300,
        "expected the full example set, found {}",
        all.len()
    );
    assert!(all.iter().any(|(n, _)| n == "lrc.txt"));
}

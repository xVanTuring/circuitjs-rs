// SPDX-License-Identifier: GPL-2.0-or-later
// Derived from CircuitJS1 (CirSim.runCircuit) by Paul Falstad and contributors.
//! The frame loop's way out: `run_circuit_until` stops early when the host
//! says the frame has run out of time, and only ever between whole steps.

mod harness;

use harness::*;

/// An RC charging circuit: nonlinear enough to be interesting to nobody, but
/// each step is a complete solve, which is all these tests need.
const RC: &str = "\
v 0 0 0 64 0 0 40 5 0 0 0.5
r 0 0 64 0 0 1000
c 64 0 64 64 0 0.000001 0 0.001
w 0 64 64 64 0
g 0 64 0 96 0
";

#[test]
fn a_host_that_never_runs_out_of_time_gets_every_iteration() {
    let mut a = Circuit::new(RC);
    let mut b = Circuit::new(RC);
    a.sim.run_circuit(50);
    b.sim.run_circuit_until(50, &mut || false);
    assert_eq!(a.sim.steps, 50);
    assert_eq!(b.sim.steps, a.sim.steps);
    assert_eq!(b.sim.st.t, a.sim.st.t);
    assert_eq!(
        b.v(64, 0),
        a.v(64, 0),
        "the same steps give the same answer"
    );
}

#[test]
fn running_out_of_time_stops_after_the_step_that_noticed() {
    let mut c = Circuit::new(RC);
    let mut asked = 0u32;
    c.sim.run_circuit_until(1000, &mut || {
        asked += 1;
        asked == 7
    });
    assert_eq!(
        asked, 7,
        "asked once per finished step, and no more after yes"
    );
    assert_eq!(c.sim.steps, 7, "the remaining 993 iterations are dropped");
    c.assert_clean();
}

#[test]
fn a_frame_cut_short_leaves_the_circuit_where_a_short_frame_would() {
    // Stopping early is the same as having been asked for fewer iterations:
    // nothing half-done carries over into the next frame.
    let mut cut = Circuit::new(RC);
    let mut short = Circuit::new(RC);
    let mut n = 0;
    cut.sim.run_circuit_until(1000, &mut || {
        n += 1;
        n == 12
    });
    short.sim.run_circuit(12);
    assert_eq!(cut.sim.st.t, short.sim.st.t);
    assert_eq!(cut.v(64, 0), short.v(64, 0));
    // And the next frame carries on identically.
    cut.sim.run_circuit(30);
    short.sim.run_circuit(30);
    assert_eq!(cut.v(64, 0), short.v(64, 0));
}

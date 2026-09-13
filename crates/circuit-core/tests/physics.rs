// SPDX-License-Identifier: GPL-2.0-or-later
//! Targeted physics checks on hand-written circuits with known answers.
//!
//! These are the tests that would catch a silently wrong stamp or a broken
//! time-stepping loop; the corpus harness only proves nothing panics.

use circuit_core::parse::read_circuit;
use circuit_core::sim::Simulator;

/// Global node index of the first post found at `(x, y)`.
fn find_node(sim: &Simulator, x: i32, y: i32) -> i32 {
    for e in &sim.elms {
        for i in 0..e.post_count() {
            let p = e.post(i);
            if p.x == x && p.y == y {
                return e.get_node(i);
            }
        }
    }
    panic!("no element post at ({x}, {y})");
}

/// Voltage of a global node; node 0 is ground by definition.
fn voltage(sim: &Simulator, n: i32) -> f64 {
    if n <= 0 {
        0.0
    } else {
        sim.st.node_voltages[(n - 1) as usize]
    }
}

fn volts_at(sim: &Simulator, x: i32, y: i32) -> f64 {
    voltage(sim, find_node(sim, x, y))
}

fn build(text: &str) -> Simulator {
    let mut sim = Simulator::new();
    read_circuit(&mut sim, text, 0);
    sim.analyze_circuit();
    assert!(
        sim.st.stop_message.is_none(),
        "analysis stopped: {:?}",
        sim.st.stop_message
    );
    sim
}

/// Two equal resistors across a 10 V source give exactly half the source.
#[test]
fn voltage_divider_halves_the_source() {
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 48 0 0 0 0 40 10 0 0 0.5
g 0 48 0 64 0
w 0 0 48 0 0
r 48 0 48 32 0 1000
r 48 32 48 48 0 1000
w 48 48 0 48 0
";
    let mut sim = build(text);
    sim.run_circuit(10);
    let vm = volts_at(&sim, 48, 32);
    assert!(
        (vm - 5.0).abs() < 5e-3,
        "midpoint should be 5 V, got {vm}"
    );
    // The top rail must still be at the source voltage.
    assert!((volts_at(&sim, 0, 0) - 10.0).abs() < 5e-3);
}

/// An RC circuit with tau = R*C reaches 1 - 1/e of the source after one tau.
#[test]
fn rc_charges_to_one_time_constant() {
    // R = 1k, C = 1uF -> tau = 1 ms. maxTimeStep = 5 us, so 200 steps is 1 tau.
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 48 0 0 0 0 40 10 0 0 0.5
g 0 48 0 64 0
w 0 0 48 0 0
r 48 0 48 32 0 1000
c 48 32 48 48 0 1e-6 0 0.001
w 48 48 0 48 0
";
    let mut sim = build(text);
    let tau = 1e-3;
    let steps = (tau / sim.st.max_time_step).round() as u32;
    assert_eq!(steps, 200);
    sim.run_circuit(steps);
    assert!((sim.st.t - tau).abs() < 1e-12, "t = {}", sim.st.t);

    let vc = volts_at(&sim, 48, 32);
    let expected = 10.0 * (1.0 - (-1.0f64).exp());
    assert!(
        (vc - expected).abs() / expected < 0.02,
        "cap should be at {expected:.4} V after one tau, got {vc:.4} V"
    );

    // And it must keep rising towards the source.
    sim.run_circuit(2000);
    let vc2 = volts_at(&sim, 48, 32);
    assert!(vc2 > vc && vc2 < 10.0, "cap went to {vc2} V");
    assert!(vc2 > 9.9, "cap should be essentially charged, got {vc2}");
}

/// A forward-biased diode with a series resistor settles at a plausible
/// forward drop for the built-in "default" model.
#[test]
fn diode_forward_drop_is_plausible() {
    // 5 V through 100 ohm into a diode. Solving
    //   5 = I*100 + Vd,  I = Is*(exp(Vd/(n*Vt)) - 1)
    // with Is = 1.7143528192808883e-7, n = 2, Vt = 0.025865 gives
    // Vd ~= 0.644 V and I ~= 43.6 mA.
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 64 0 0 0 0 40 5 0 0 0.5
g 0 64 0 80 0
w 0 0 48 0 0
r 48 0 48 32 0 100
d 48 32 48 64 2 default
w 48 64 0 64 0
";
    let mut sim = build(text);
    sim.run_circuit(500);

    let vd = volts_at(&sim, 48, 32) - volts_at(&sim, 48, 64);
    // The series resistor runs from (48,0) to (48,32); the wire from (0,0) to
    // (48,0) is the same node as the source's top terminal.
    let current = (volts_at(&sim, 48, 0) - volts_at(&sim, 48, 32)) / 100.0;

    // Analytically the diode drop is ~0.644 V; allow a generous band.
    assert!(
        (0.58..0.72).contains(&vd),
        "diode drop should be ~0.644 V, got {vd}"
    );
    // ... and the resulting current must match what the node voltages imply.
    let analytic = 1.7143528192808883e-7
        * ((vd / (2.0 * 0.025865)).exp() - 1.0);
    assert!(
        (current - analytic).abs() < analytic * 0.05,
        "current from the resistor ({current}) disagrees with the diode equation ({analytic})"
    );
    assert!(
        (0.03..0.06).contains(&current),
        "current should be ~43.6 mA, got {current}"
    );
}

/// A reverse-biased Zener clamps near its breakdown voltage.
#[test]
fn zener_clamps_at_breakdown() {
    // 10 V through 1k into a 5.6 V zener (the built-in default-zener model).
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 64 0 0 0 0 40 10 0 0 0.5
g 0 64 0 80 0
w 0 0 48 0 0
r 48 0 48 32 0 1000
d 48 64 48 32 2 default-zener
w 48 64 0 64 0
";
    let mut sim = build(text);
    sim.run_circuit(500);
    // The diode is now oriented cathode-up, so the node sits at the clamp.
    let vnode = volts_at(&sim, 48, 32);
    assert!(
        (5.0..6.5).contains(&vnode),
        "zener should clamp near 5.6 V, got {vnode}"
    );
}

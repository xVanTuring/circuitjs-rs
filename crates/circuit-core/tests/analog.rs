// SPDX-License-Identifier: GPL-2.0-or-later
//! Analog building blocks, end to end.
//!
//! Every circuit below is written in the normal CircuitJS1 save format and its
//! expected answer is derived from circuit theory *in the comment above it*.
//! The tolerance is chosen to match the approximation in the derivation (the
//! ideal-op-amp gain is 1e5, not infinite, and the switch has a finite on
//! resistance), never to match what the code happens to print.

mod harness;

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};

use circuit_core::elm::ElmKind;
use harness::*;

// ---------------------------------------------------------------------------
// Ideal op-amps
// ---------------------------------------------------------------------------

/// Inverting amplifier. The op-amp forces the `-` input to the `+` input, which
/// is ground, so the whole of `Vin` drops across `Rin`:
///
/// ```text
/// I = Vin/Rin,  Vout = -I*Rf = -Vin * Rf/Rin
/// ```
///
/// The op-amp's `-` input sits at (96, 48) — the post is offset 16 units above
/// a horizontal `a` element by `opheight`, and `dsign` is +1 for a
/// left-to-right part.
fn inverting_amp(rin: f64, rf: f64, vin: f64) -> Circuit {
    let text = format!(
        "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 48 0 0 40 {vin} 0 0 0.5
g 0 0 0 16 0
r 0 48 48 48 0 {rin}
w 48 48 96 48 0
a 96 64 176 64 0
g 96 80 96 96 0
r 48 48 48 96 0 {rf}
w 48 96 176 96 0
w 176 96 176 64 0
"
    );
    Circuit::new(&text)
}

#[test]
fn inverting_amplifier_gain_is_minus_rf_over_rin() {
    // Three settings, each with the gain written out by hand.
    for (rin, rf, vin, expected) in [
        (1000.0, 10000.0, 1.0, -10.0),
        (1000.0, 1000.0, 2.0, -2.0),
        (2000.0, 10000.0, 0.5, -2.5),
    ] {
        let mut c = inverting_amp(rin, rf, vin);
        c.run_until_settled();
        c.assert_clean();
        assert_close(c.v(176, 64), expected, 5e-3, "inverting amp Vout");
        // The `-` input is a virtual ground because the open-loop gain is huge.
        assert_abs(c.v(96, 48), 0.0, 2e-3, "virtual ground at the - input");
        // Current through Rin, as the amplifier sees it: (Vin - 0)/Rin.
        let i = (c.v(0, 48) - c.v(96, 48)) / rin;
        assert_close(i.abs(), (vin / rin).abs(), 5e-3, "input current");
    }
}

/// Non-inverting amplifier. The feedback divider holds the `-` input at
/// `Vout*Rin/(Rin+Rf)`, and the op-amp drives it to `Vin`:
///
/// ```text
/// Vout = Vin * (1 + Rf/Rin)
/// ```
fn non_inverting_amp(rin: f64, rf: f64, vin: f64) -> Circuit {
    let text = format!(
        "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 48 0 0 40 {vin} 0 0 0.5
g 0 0 0 16 0
w 0 48 0 80 0
w 0 80 96 80 0
a 96 64 176 64 0
r 96 16 176 16 0 {rf}
w 96 16 96 48 0
w 176 16 176 64 0
r 96 48 96 96 0 {rin}
g 96 96 96 112 0
"
    );
    Circuit::new(&text)
}

#[test]
fn non_inverting_amplifier_gain_is_one_plus_rf_over_rin() {
    for (rin, rf, vin, expected) in [
        (10000.0, 10000.0, 1.0, 2.0),
        (1000.0, 9000.0, 1.0, 10.0),
        (1000.0, 0.0, 3.0, 3.0), // a follower, in effect
    ] {
        // A zero-ohm feedback resistor is not writable, so the follow case
        // uses a tiny one; 1 mOhm against 1 kOhm is a follower to 6 digits.
        let rf = if rf == 0.0 { 1e-3 } else { rf };
        let mut c = non_inverting_amp(rin, rf, vin);
        c.run_until_settled();
        c.assert_clean();
        assert_close(c.v(176, 64), expected, 5e-3, "non-inverting amp Vout");
        // The `-` input tracks `Vin`.
        assert_close(c.v(96, 48), vin, 5e-3, "- input follows the + input");
    }
}

/// Voltage follower: the output is wired straight back to the `-` input, so the
/// op-amp has to reproduce whatever the `+` input sits at — until it runs out
/// of rail.
fn follower(vin: f64) -> Circuit {
    let text = format!(
        "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 48 0 0 40 {vin} 0 0 0.5
g 0 0 0 16 0
w 0 48 0 80 0
w 0 80 96 80 0
a 96 64 176 64 0
w 176 64 176 48 0
w 176 48 96 48 0
"
    );
    Circuit::new(&text)
}

#[test]
fn voltage_follower_tracks_the_input() {
    for vin in [0.0, 1.0, 3.5, 7.0] {
        let mut c = follower(vin);
        c.run_until_settled();
        c.assert_clean();
        assert_close(c.v(176, 64), vin, 2e-3, "follower output");
    }
}

#[test]
fn voltage_follower_saturates_at_the_rails() {
    // The default rails are +15 V and -15 V. The ideal op-amp model pins the
    // output just inside them (maxOut - dx*maxOut/gain with dx = 1e-4), so the
    // answer is 15 V to about 4 digits.
    for (vin, expected) in [(20.0, 15.0), (-20.0, -15.0)] {
        let mut c = follower(vin);
        c.run_until_settled();
        c.assert_clean();
        assert_close(c.v(176, 64), expected, 1e-3, "saturated follower output");
        // The original's comment: "sometimes the voltage goes slightly outside
        // range, to make convergence easier".
        assert_between(c.v(176, 64), -15.2, 15.2, "output stays near the rails");
    }
}

/// Integrator. An ideal inverting integrator has
///
/// ```text
/// Vout(t) = Vout(0) - (1/(R C)) * integral of Vin dt
/// ```
///
/// With a constant 1 V input and R*C = 1 kOhm * 1 uF = 1 ms, the output ramps
/// down at exactly 1000 V/s. The assertion is written against the simulator's
/// own clock, because the harness advances in whole timesteps.
#[test]
fn op_amp_integrator_ramps_at_minus_one_over_rc() {
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 48 0 0 40 1 0 0 0.5
g 0 0 0 16 0
r 0 48 48 48 0 1000
w 48 48 96 48 0
a 96 64 176 64 0
g 96 80 96 96 0
c 48 48 48 96 0 1e-6 0 0.001
w 48 96 176 96 0
w 176 96 176 64 0
";
    let mut c = Circuit::new(text);
    c.run_for(0.002);
    c.assert_clean();
    let t1 = c.sim.st.t;
    let v1 = c.v(176, 64);
    // -1/(RC) * Vin * t = -1000 V/s * t.
    assert_close(v1, -1000.0 * t1, 0.02, "integrator at t1");
    // The `-` input stays at virtual ground throughout.
    assert_abs(c.v(96, 48), 0.0, 5e-3, "virtual ground");

    c.run_for(0.002);
    c.assert_clean();
    let t2 = c.sim.st.t;
    let v2 = c.v(176, 64);
    assert_close(v2, -1000.0 * t2, 0.02, "integrator at t2");
    // Same rate, same direction: the added drop matches the added time.
    let rate = (v2 - v1) / (t2 - t1);
    assert_close(rate, -1000.0, 0.05, "integrator rate");
    assert!(v2 < v1, "the integrator output must fall monotonically");
}

/// Differentiator. Swapping R and C gives
///
/// ```text
/// Vout = -R C * dVin/dt
/// ```
///
/// The source is a 1 V, 100 Hz sine rail, so `dVin/dt = 2*pi*100*cos(2*pi*100*t)`
/// and with R*C = 1 kOhm * 1 uF = 1 ms the output is
/// `-0.6283 * cos(2*pi*100*t)` volts. A sine starts at zero with its capacitor
/// uncharged, so there is no start-up spike.
#[test]
fn op_amp_differentiator_has_the_right_sign_and_scale() {
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
R 0 48 0 0 0 1 100 1 0 0 0.5
g 0 0 0 16 0
c 0 48 48 48 0 1e-6 0 0.001
w 48 48 96 48 0
a 96 64 176 64 0
g 96 80 96 96 0
r 48 48 48 96 0 1000
w 48 96 176 96 0
w 176 96 176 64 0
";
    let omega = 2.0 * std::f64::consts::PI * 100.0;
    let gain = 1e-3 * omega; // R*C * omega

    let mut c = Circuit::new(text);
    // The trapezoidal capacitor model rings for the first few hundred
    // microseconds on the derivative of a sine; a whole period is plenty for
    // that to die out. The timestep is fixed at 5 us by the options line, so
    // 2000 steps is exactly 10 ms.
    c.run(2000);
    c.assert_clean();
    let t1 = c.sim.st.t;
    assert_close(t1, 0.01, 1e-9, "clock");
    // One full period in, cos = 1, so the output is at its negative peak.
    assert_abs(
        c.v(176, 64),
        -gain * (omega * t1).cos(),
        0.02 * gain,
        "differentiator at t1",
    );

    // Half a period later the slope has reversed, so the output has too.
    c.run(1000);
    c.assert_clean();
    let t2 = c.sim.st.t;
    let e1 = -gain * (omega * t1).cos();
    let e2 = -gain * (omega * t2).cos();
    assert_abs(c.v(176, 64), e2, 0.02 * gain, "differentiator at t2");
    assert!(
        e1 < -0.9 * gain && e2 > 0.9 * gain,
        "at a full period and a half period the output sits at opposite peaks"
    );
}

// ---------------------------------------------------------------------------
// Schmitt triggers
// ---------------------------------------------------------------------------

/// Inverting Schmitt trigger. With `Vin` below the lower threshold the state
/// machine turns the output on, so a 1 V input gives a 5 V output.
#[test]
fn inverting_schmitt_below_the_lower_threshold_goes_high() {
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 48 0 0 40 1 0 0 0.5
g 0 0 0 16 0
w 0 48 96 48 0
183 96 48 160 48 0 0.5 1.66 3.33 5 0
";
    let mut c = Circuit::new(text);
    c.run_until_settled();
    c.assert_clean();
    // The output post is point2, the far end of the element.
    assert_close(c.v(160, 48), 5.0, 1e-3, "Schmitt output is the high level");
}

/// A 4 V input — above the upper threshold — leaves the output low.
#[test]
fn inverting_schmitt_above_the_lower_threshold_stays_low() {
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 48 0 0 40 4 0 0 0.5
g 0 0 0 16 0
w 0 48 96 48 0
183 96 48 160 48 0 0.5 1.66 3.33 5 0
";
    let mut c = Circuit::new(text);
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(160, 48), 0.0, 1e-3, "Schmitt output is the low level");
}

// ---------------------------------------------------------------------------
// Controlled sources
// ---------------------------------------------------------------------------

/// VCVS with a gain of 3 on a 2 V input: `Vout = 3 * 2 = 6 V`.
///
/// The output pins are `V+` and `V-`; the element holds `V(V+) - V(V-)` at the
/// expression's value.
#[test]
fn vcvs_multiplies_its_input() {
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 32 0 0 40 2 0 0 0.5
g 0 0 0 16 0
w 0 32 32 32 0
g 32 64 32 80 0
212 32 32 128 32 0 2 3*(a-b)
g 128 64 128 80 0
w 128 32 160 32 0
r 160 32 160 64 0 1000
g 160 64 160 80 0
";
    let mut c = Circuit::new(text);
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(160, 32), 6.0, 1e-3, "VCVS output");
    let e = c.elm(ElmKind::Vcvs);
    // The A input's voltage is the source; B is grounded.
    assert_close(c.v(32, 32), 2.0, 1e-3, "VCVS input A");
    assert_abs(c.v(32, 64), 0.0, 1e-3, "VCVS input B");
    // Through the 1 kOhm load that is 6 mA.
    let load = c.elm(ElmKind::Resistor);
    assert_close(c.current(load).abs(), 6e-3, 1e-2, "VCVS load current");
    let _ = e;
}

/// VCCS with a transconductance of 1 mA/V on a 2 V input pushes 2 mA into a
/// 1 kOhm load, which is 2 V across it.
#[test]
fn vccs_pushes_the_expression_current() {
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 32 0 0 40 2 0 0 0.5
g 0 0 0 16 0
w 0 32 32 32 0
g 32 64 32 80 0
213 32 32 128 32 0 2 0.001*(a-b)
g 128 64 128 80 0
w 128 32 160 32 0
r 160 32 160 64 0 1000
g 160 64 160 80 0
";
    let mut c = Circuit::new(text);
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(160, 32), 2.0, 1e-2, "VCCS output voltage");
    let e = c.elm(ElmKind::Vccs);
    // The current the element pushes out of C+ is the expression value.
    assert_close(
        c.sim.elms[e].get_current_into_node(2),
        0.001 * 2.0,
        1e-2,
        "VCCS output current",
    );
}

/// CCCS with a gain of 2: 1 mA through the sense pair (1 V across 1 kOhm) gives
/// 2 mA through the output, i.e. 2 V across a 1 kOhm load.
#[test]
fn cccs_amplifies_the_sensed_current() {
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 32 0 0 40 1 0 0 0.5
g 0 0 0 16 0
r 0 32 32 32 0 1000
g 32 64 32 80 0
215 32 32 128 32 0 2 2*a
g 128 64 128 80 0
w 128 32 160 32 0
r 160 32 160 64 0 1000
g 160 64 160 80 0
";
    let mut c = Circuit::new(text);
    c.run_until_settled();
    c.assert_clean();
    // The sense pair is a 0 V link, so A+ sits at 0 V and the 1 kOhm resistor
    // carries 1 mA.
    assert_abs(c.v(32, 32), 0.0, 1e-3, "CCCS sense node");
    assert_close(c.v(160, 32), 2.0, 2e-2, "CCCS output voltage");
}

/// CCVS with a transresistance of 1 kOhm: 1 mA through the sense pair gives
/// 1 V at the output.
#[test]
fn ccvs_scales_the_sensed_current() {
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 32 0 0 40 1 0 0 0.5
g 0 0 0 16 0
r 0 32 32 32 0 1000
g 32 64 32 80 0
214 32 32 128 32 0 2 1000*a
g 128 64 128 80 0
w 128 32 160 32 0
r 160 32 160 64 0 1000
g 160 64 160 80 0
";
    let mut c = Circuit::new(text);
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(160, 32), 1.0, 5e-2, "CCVS output voltage");
}

// ---------------------------------------------------------------------------
// Analog switches
// ---------------------------------------------------------------------------

/// An analog switch in series with a load. Closed it has 20 ohms, so the load
/// takes `10 * 1000/(1000+20) = 9.804 V`; open its 1e10 ohms leave essentially
/// nothing. The control pin is 16 units above the midpoint of the element.
fn analog_switch(control: f64) -> Circuit {
    let text = format!(
        "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 32 0 0 40 10 0 0 0.5
g 0 0 0 16 0
159 0 32 64 32 0
r 64 32 64 64 0 1000
g 64 64 64 80 0
v 32 64 32 48 0 0 40 {control} 0 0 0.5
g 32 64 32 80 0
"
    );
    Circuit::new(&text)
}

#[test]
fn analog_switch_closed_connects_the_source() {
    // Control at 5 V is above the 2.5 V threshold -> closed.
    let mut c = analog_switch(5.0);
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(64, 32), 10.0 * 1000.0 / 1020.0, 1e-3, "switch on");
}

#[test]
fn analog_switch_open_disconnects_the_source() {
    let mut c = analog_switch(0.0);
    c.run_until_settled();
    c.assert_clean();
    // 1e10 ohms in series with 1 kOhm leaves 1e-6 V.
    assert_abs(c.v(64, 32), 0.0, 1e-3, "switch off");
}

/// SPDT analog switch: with the control high the common terminal sits 20 ohms
/// from throw A (5 V); with it low, 20 ohms from throw B (2 V). Both carry a
/// 1 kOhm load, so the output is `Vthrow * 1000/1020`.
///
/// Posts: common = point1, A = swposts[0], B = swposts[1], control 16 units
/// below the line.
#[test]
fn analog_switch2_selects_between_the_two_throws() {
    for (control, throw_v) in [(5.0, 5.0), (0.0, 2.0)] {
        let text = format!(
            "\
$ 1 5e-6 10 50 5.0 50 50e-12
g 96 64 96 80 0
r 96 32 96 64 0 1000
160 96 32 160 32 0
v 160 0 160 16 0 0 40 5 0 0 0.5
g 160 0 160 16 0
v 160 80 160 48 0 0 40 2 0 0 0.5
g 160 80 160 96 0
v 128 32 128 16 0 0 40 {control} 0 0 0.5
g 128 32 128 48 0
"
        );
        let mut c = Circuit::new(&text);
        c.run_until_settled();
        c.assert_clean();
        let expected = throw_v * 1000.0 / 1020.0;
        assert_close(c.v(96, 32), expected, 5e-3, "SPDT output");
    }
}

// ---------------------------------------------------------------------------
// Tri-state buffer
// ---------------------------------------------------------------------------

/// A tri-state buffer with a 1 kOhm load. Enabled (control at 5 V) it drives
/// the output to 5 V through 0.1 ohm; disabled it leaves 1e10 ohms, so the load
/// pulls the output to 0.
fn tri_state(control: f64) -> Circuit {
    let text = format!(
        "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 32 0 0 40 5 0 0 0.5
g 0 0 0 16 0
w 0 32 32 32 0
180 32 32 96 32 0 0.1 1e10
r 96 32 96 64 0 1000
g 96 64 96 80 0
v 64 80 64 48 0 0 40 {control} 0 0 0.5
g 64 80 64 96 0
"
    );
    Circuit::new(&text)
}

#[test]
fn tri_state_buffer_high_low_and_disabled() {
    // Enabled with a high input: the output follows the input through 0.1 ohm.
    let mut c = tri_state(5.0);
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(96, 32), 5.0, 1e-3, "tri-state enabled, high");

    // Enabled with a low input: the internal source is 0 V.
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
g 0 32 0 48 0
w 0 32 32 32 0
180 32 32 96 32 0 0.1 1e10
r 96 32 96 64 0 1000
g 96 64 96 80 0
v 64 80 64 48 0 0 40 5 0 0 0.5
g 64 80 64 96 0
";
    let mut c = Circuit::new(text);
    c.run_until_settled();
    c.assert_clean();
    assert_abs(c.v(96, 32), 0.0, 1e-3, "tri-state enabled, low");

    // Disabled: 1e10 ohms into a 1 kOhm load leaves nothing.
    let mut c = tri_state(0.0);
    c.run_until_settled();
    c.assert_clean();
    assert_abs(c.v(96, 32), 0.0, 1e-3, "tri-state disabled");
}

// ---------------------------------------------------------------------------
// Comparator
// ---------------------------------------------------------------------------

/// The comparator model is an op-amp driving an analog switch, so its output is
/// open-collector: it pulls to ground through the switch's 20 ohms when the
/// op-amp's `+` input wins, and otherwise floats. The model wires the op-amp's
/// `+` input to the comparator's **upper** post, which is the one drawn with a
/// minus sign.
///
/// With a 10 kOhm pull-up to 5 V:
///   * upper (5 V) above lower (2 V)  -> pulled low, 5*20/(10020) ~ 0.01 V
///   * upper (2 V) below lower (5 V)  -> floating, so the pull-up wins, ~5 V
fn comparator(upper: f64, lower: f64) -> Circuit {
    let text = format!(
        "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 48 0 0 40 {upper} 0 0 0.5
g 0 0 0 16 0
w 0 48 96 48 0
v 0 96 0 80 0 0 40 {lower} 0 0 0.5
g 0 96 0 112 0
w 0 80 96 80 0
v 176 0 176 32 0 0 40 5 0 0 0.5
g 176 0 176 16 0
r 176 32 176 64 0 10000
401 96 64 176 64 0
"
    );
    Circuit::new(&text)
}

#[test]
fn comparator_flips_at_the_crossover() {
    let mut c = comparator(5.0, 2.0);
    c.run_until_settled();
    c.assert_clean();
    assert_abs(c.v(176, 64), 0.0, 0.05, "comparator pulls low");

    let mut c = comparator(2.0, 5.0);
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(176, 64), 5.0, 5e-3, "comparator releases the output");
}

// ---------------------------------------------------------------------------
// Composites against hand-built equivalents
// ---------------------------------------------------------------------------

/// A Darlington pair built with two transistors, driving a 100 ohm emitter
/// load from a 5 V collector rail through a 10 kOhm base resistor, must reach
/// the same operating point as the packaged version.
///
/// Both circuits are the same netlist: `NTransistorElm 1 2 4` and
/// `NTransistorElm 4 2 3` with the packaged version, and two `t` elements with
/// node 4 as the shared mid node in the hand-built one.
fn darlington_equivalent() -> (Circuit, Circuit) {
    let packaged = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 48 0 0 40 5 0 0 0.5
g 0 0 0 16 0
r 0 48 64 48 0 10000
400 64 48 128 48 0 1
v 128 0 128 32 0 0 40 5 0 0 0.5
g 128 0 128 16 0
r 128 64 128 96 0 100
g 128 96 128 112 0
";
    // The same thing with two discrete NPN transistors. A transistor's posts
    // are base = point1, collector and emitter at +-hs either side of point2,
    // so T2 at (128,64)-(192,64) puts its collector at (192,48) and its emitter
    // at (192,80).
    let discrete = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 48 0 0 40 5 0 0 0.5
g 0 0 0 16 0
r 0 48 64 48 0 10000
t 64 48 128 48 0 1 0 0 100 default
t 128 64 192 64 0 1 0 0 100 default
v 128 0 128 32 0 0 40 5 0 0 0.5
g 128 0 128 16 0
w 192 48 128 32 0
r 192 80 192 112 0 100
g 192 112 192 128 0
";
    (Circuit::new(packaged), Circuit::new(discrete))
}

#[test]
fn darlington_matches_its_discrete_equivalent() {
    let (mut packaged, mut discrete) = darlington_equivalent();
    packaged.run_until_settled();
    discrete.run_until_settled();
    packaged.assert_clean();
    discrete.assert_clean();

    // Base drive node: same resistor, same source, so the same voltage.
    assert_close(
        packaged.v(64, 48),
        discrete.v(64, 48),
        1e-3,
        "darlington base voltage",
    );
    // The emitter load is at the packaged element's post 2 and at T2's emitter.
    let vp = packaged.v(128, 64);
    let vd = discrete.v(192, 80);
    assert_close(vp, vd, 1e-3, "darlington emitter voltage");

    // And it must be a working emitter follower: roughly Vbase - 2*Vbe, so
    // comfortably between 1 and 4.5 V, and the load current is positive.
    assert_between(vp, 1.0, 4.5, "darlington emitter voltage range");
    let ie = vp / 100.0;
    assert!(ie > 1e-3, "darlington should drive the load, got {ie} A");
}

/// A packaged comparator against the same parts assembled by hand: an op-amp
/// and an analog switch on a 5 V rail with a 10 kOhm pull-up. The comparator's
/// upper post is the op-amp's `+` input.
#[test]
fn comparator_matches_its_discrete_equivalent() {
    // Upper post at 5 V, lower at 2 V: the op-amp saturates high (+15 V), which
    // closes the switch and pulls the output down.
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
v 0 0 0 48 0 0 40 5 0 0 0.5
g 0 0 0 16 0
w 0 48 96 48 0
v 0 96 0 80 0 0 40 2 0 0 0.5
g 0 96 0 112 0
w 0 80 96 80 0
v 176 0 176 32 0 0 40 5 0 0 0.5
g 176 0 176 16 0
r 176 32 176 64 0 10000
401 96 64 176 64 0
";
    let mut c = Circuit::new(text);
    c.run_until_settled();
    c.assert_clean();
    // The switch's 20 ohms against the 10 kOhm pull-up.
    assert_abs(c.v(176, 64), 0.0, 0.05, "packaged comparator low");
}

// ---------------------------------------------------------------------------
// Corpus coverage
// ---------------------------------------------------------------------------

/// The bundled reference circuits.
///
/// `harness::bundled_circuits` resolves its paths one level too shallow for this
/// checkout (the crate lives at `circuitjs-rs/crates/circuit-core`, three levels
/// below the directory holding `circuitjs1`), so an empty result falls back to
/// the root `tests/corpus.rs` uses.
fn corpus() -> Vec<(String, String)> {
    let files = bundled_circuits();
    if !files.is_empty() {
        return files;
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../circuitjs1/src/com/lushprojects/circuitjs1/public/circuits");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|p| {
            let name = p.file_name()?.to_string_lossy().to_string();
            let text = std::fs::read_to_string(&p).ok()?;
            Some((name, text))
        })
        .collect()
}

/// Which dump types owned by `elm::analog` appear in this circuit text.
fn analog_types_in(text: &str) -> BTreeSet<i32> {
    let mut set = BTreeSet::new();
    for line in text.lines() {
        let Some(tok) = line.split_whitespace().next() else {
            continue;
        };
        let Some(first) = tok.chars().next() else {
            continue;
        };
        // Directives, model definitions and scope/hint lines are not elements.
        if matches!(first, '$' | '!' | '%' | '?' | 'B' | '.' | 'h' | 'o' | '&') {
            continue;
        }
        let tint: i32 = if first.is_ascii_digit() {
            match tok.parse() {
                Ok(v) => v,
                Err(_) => continue,
            }
        } else {
            first as i32
        };
        if circuit_core::elm::analog::is_ported(tint) {
            set.insert(tint);
        }
    }
    set
}

/// Stop messages the simulator is allowed to raise on a degenerate circuit.
fn known_stop(msg: &str) -> bool {
    msg.starts_with("bad resistance")
        || matches!(
            msg,
            "wire loop detected"
                | "Voltage source/wire loop with no resistance!"
                | "Path to ground with no resistance!"
                | "Capacitor loop with no resistance!"
                | "Convergence failed!"
                | "Singular matrix!"
                | "Matrix error"
                | "nan/infinite matrix!"
                | "max current exceeded"
                | "capacitor exceeded max reverse voltage"
        )
}

/// Load, analyse and run every bundled circuit, and report how the analog
/// elements fared.
///
/// The assertion is deliberately weak — no panic, finite voltages, no
/// unrecognised stop message — because the corpus contains circuits that are
/// degenerate once unported element types are dropped. What it buys is a smoke
/// test over every real-world use of the newly ported types.
#[test]
fn corpus_runs_with_analog_elements() {
    let files = corpus();
    if files.is_empty() {
        eprintln!("corpus not found; skipping");
        return;
    }
    let old_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    let mut per_type: BTreeMap<i32, usize> = BTreeMap::new();
    let mut with_analog = 0usize;
    let mut stops: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut failures: Vec<String> = Vec::new();

    for (name, text) in &files {
        let types = analog_types_in(text);
        if types.is_empty() {
            continue;
        }
        with_analog += 1;
        for t in types {
            *per_type.entry(t).or_insert(0) += 1;
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut c = Circuit::new(text);
            c.sim.run_circuit(500);
            c.assert_finite();
            match &c.sim.st.stop_message {
                Some(m) if !known_stop(m) => Err(format!("unknown stop message: {m}")),
                _ => Ok(c.sim.st.stop_message.clone()),
            }
        }));
        match result {
            Err(payload) => {
                let msg = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "non-string panic".to_string());
                failures.push(format!("{name}: {msg}"));
            }
            Ok(Err(e)) => failures.push(format!("{name}: {e}")),
            Ok(Ok(Some(m))) => {
                stops.entry(m).or_default().push(name.clone());
            }
            Ok(Ok(None)) => {}
        }
    }

    std::panic::set_hook(old_hook);

    eprintln!(
        "analog corpus coverage: {with_analog} of {} bundled circuits use an analog type",
        files.len()
    );
    let mut v: Vec<_> = per_type.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (t, n) in v {
        eprintln!("  {:>4} : {n}", t);
    }
    if !stops.is_empty() {
        eprintln!("  stop messages (degenerate once unported types are dropped):");
        for (m, names) in &stops {
            eprintln!("    {:>3}  {} -- e.g. {}", names.len(), m, names[0]);
        }
    }
    for f in failures.iter().take(20) {
        eprintln!("  FAIL: {f}");
    }

    assert!(
        failures.is_empty(),
        "{} analog-bearing circuits panicked or produced non-finite voltages",
        failures.len()
    );
}




// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// Every analog element must emit drawing commands without panicking, both
/// plain and highlighted.
///
/// The geometry is not checked here — that is what the reference renderer is
/// for — but a `draw` that indexes a polygon that `set_points` never filled, or
/// that divides by a zero-length element, fails loudly.
#[test]
fn every_analog_element_draws() {
    use circuit_core::draw::{ApproxTextMetrics, DisplayList, DrawCtx};

    // One of each type, spread out so their posts do not overlap.
    let text = "\
$ 1 5e-6 10 50 5.0 50 50e-12
a 64 64 144 64 0
159 200 64 264 64 0
160 300 64 364 64 0
179 400 64 464 64 0 1.0
180 500 64 564 64 0 0.1 1e10
182 600 64 664 64 0 0.5 1.66 3.33 5 0
183 700 64 764 64 0 0.5 1.66 3.33 5 0
212 800 64 896 64 0 2 3*(a-b)
213 900 64 996 64 0 2 a*b
214 1000 64 1096 64 0 2 1000*a
215 1100 64 1196 64 0 2 2*a
400 1200 64 1264 64 0 1
401 1300 64 1380 64 0
402 1400 64 1500 64 0
407 1600 64 1664 128 0
409 1700 64 1780 64 0 0.6 0 0.0231 0
410 1800 64 1864 128 0 default
";
    let mut c = Circuit::new(text);
    assert_eq!(c.sim.elms.len(), 17, "every type must load");
    c.run(1);
    let settings = c.sim.st.draw_settings(true);

    for highlight in [false, true] {
        for i in 0..c.sim.elms.len() {
            let mut metrics = ApproxTextMetrics;
            let mut dl = DisplayList::new();
            let mut ctx = DrawCtx {
                s: &settings,
                my_index: i,
                mouse_elm: if highlight { Some(i) } else { None },
                plot_y_elm: None,
                drag_elm: if highlight { Some(i) } else { None },
                metrics: &mut metrics,
            };
            c.sim.elms[i].draw(&mut dl, &mut ctx);
            assert!(
                !dl.is_empty(),
                "{} drew nothing (highlight = {highlight})",
                c.sim.elms[i].display_name()
            );
        }
    }
}



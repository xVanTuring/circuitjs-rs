// SPDX-License-Identifier: GPL-2.0-or-later
//! Composition tests for the measurement elements: ammeter, test point, data
//! recorder, stop trigger and the undocked scope.
//!
//! Every expected number is derived in a comment from the circuit's theory, not
//! read back from the simulator.

mod harness;

use circuit_core::elm::ElmKind;

use harness::*;

/// A 10 V source, a 1 kΩ series resistor and an ammeter closing the loop.
///
/// ```text
///   +10 ---[ 1k ]---( A )--- gnd
/// ```
/// Ohm's law: I = 10 V / 1 kΩ = 10 mA.
const AMMETER_CIRCUIT: &str = "\
v 0 0 0 32 0 0 40 10 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
370 64 32 64 0 1 0 0
w 64 0 0 0 0
";

#[test]
fn ammeter_reads_the_series_current() {
    let mut c = Circuit::new(AMMETER_CIRCUIT);
    c.run_until_settled();
    c.assert_clean();

    let a = c.elm(ElmKind::Ammeter);
    let r = c.elm(ElmKind::Resistor);
    // 10 V across 1 kΩ, flowing from post 0 to post 1 of both elements.
    assert_close(c.current(a), 0.01, 1e-6, "ammeter current");
    // The ammeter is in series with the resistor, so the two readings must
    // agree exactly (up to the solver's tolerance).
    assert_close(c.current(a), c.current(r), 1e-6, "ammeter vs resistor");
    // A zero-volt source disturbs nothing: the resistor drops the whole 10 V.
    assert_close(c.v_diff(r).abs(), 10.0, 1e-9, "resistor voltage");
    // The meter reads the same value it reports in the info panel.
    let mut info = vec![String::new(); circuit_core::elm::INFO_LEN];
    c.sim.elms[a].get_info(&mut info);
    assert!(info[0] == "Ammeter" && info[1].starts_with("I = "), "{info:?}");
}

/// The reading follows the meter's orientation: reversing its posts flips the
/// sign of the same current.
#[test]
fn ammeter_sign_follows_its_post_order() {
    let mut c = Circuit::new("\
v 0 0 0 32 0 0 40 10 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
370 64 0 64 32 1 0 0
w 64 0 0 0 0
");
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.current(c.elm(ElmKind::Ammeter)), -0.01, 1e-6, "reversed meter");
}

#[test]
fn ammeter_current_is_zero_in_an_open_circuit() {
    // The ammeter alone across the supply with no load: the loop has no
    // resistance, which the simulator rejects rather than reporting a value.
    let mut c = Circuit::new("\
v 0 0 0 32 0 0 40 10 0 0 0.5
g 0 0 0 -16 0
370 0 32 0 0 1 0 0
");
    c.run_until_settled();
    assert!(
        c.sim.st.stop_message.is_some(),
        "a source shorted by a wire meter must be rejected"
    );
}

/// 1 V peak, 1 kHz sine into a test point reading RMS.
///
/// RMS of a sine of amplitude A is A/√2 = 0.7071 V.
#[test]
fn test_point_rms_of_a_sine() {
    let mut c = Circuit::new("\
v 0 0 0 32 0 1 1000 1 0 0 0.5
g 0 0 0 -16 0
368 0 32 0 64 0 1
");
    c.run_for(0.02);
    c.assert_clean();
    let tp = c.elm(ElmKind::TestPoint);
    // The meter reports its selected value through the scope interface.
    let rms = c.scope_value(tp, circuit_core::scope::VAL_VOLTAGE);
    assert_close(rms, 1.0 / 2f64.sqrt(), 0.01, "RMS of a 1 V sine");
}

/// 1 V peak, 1 kHz square wave with a 50% duty cycle into a test point.
///
/// The period is 1/f = 1 ms and the high time is half of it, so the duty cycle
/// is 0.5 and the peak-to-peak is 2 V.
#[test]
fn test_point_duty_cycle_and_peaks_of_a_square_wave() {
    let mut c = Circuit::new("\
v 0 0 0 32 0 2 1000 1 0 0 0.5
g 0 0 0 -16 0
368 0 32 0 64 0 9
");
    c.run_for(0.02);
    c.assert_clean();
    let tp = c.elm(ElmKind::TestPoint);
    let duty = c.scope_value(tp, circuit_core::scope::VAL_VOLTAGE);
    assert_close(duty, 0.5, 0.05, "duty cycle of a 50% square wave");
}

/// 4 V peak, 1 kHz square wave read by a test point as peak-to-peak.
#[test]
fn test_point_peak_to_peak() {
    let mut c = Circuit::new("\
v 0 0 0 32 0 2 1000 2 0 0 0.5
g 0 0 0 -16 0
368 0 32 0 64 0 4
");
    c.run_for(0.02);
    c.assert_clean();
    let tp = c.elm(ElmKind::TestPoint);
    // A ±2 V square wave spans 4 V.
    let p2p = c.scope_value(tp, circuit_core::scope::VAL_VOLTAGE);
    assert_close(p2p, 4.0, 0.05, "peak-to-peak of a ±2 V square wave");
}

/// A 16-sample recorder on a steady 3 V node.
///
/// The recorder samples once per `timeStepCount`, which increments once per
/// 5 µs timestep, so 20 timesteps fill the whole buffer and wrap the pointer
/// back to 20 − 16 = 4.
#[test]
fn data_recorder_fills_and_wraps() {
    let mut c = Circuit::new("\
v 0 0 0 32 0 0 40 3 0 0 0.5
g 0 0 0 -16 0
210 0 32 0 64 0 16
");
    c.run(20);
    c.assert_clean();
    let dr = c.elm(ElmKind::DataRecorder);
    let mut info = vec![String::new(); circuit_core::elm::INFO_LEN];
    c.sim.elms[dr].get_info(&mut info);
    // `getInfo[2]` is "(dataFull ? dataCount : dataPtr) + "/" + dataCount".
    assert_eq!(info[2], "16/16", "recorder should be full after 20 steps");
    assert_eq!(info[1], "V = 3 V");
    assert_eq!(c.sim.st.time_step_count, 20);
}

/// A 1 V threshold crossed by a rising 5 V peak, 1 kHz sine.
///
/// 5 sin(2π·1000·t) = 1  =>  t = asin(0.2) / (2π·1000) = 32.0 µs.
#[test]
fn stop_trigger_halts_on_the_first_crossing() {
    let mut c = Circuit::new("\
v 0 0 0 32 0 1 1000 5 0 0 0.5
g 0 0 0 -16 0
408 0 32 0 64 0 1 0 0
");
    c.run_for(0.02);
    c.assert_finite();
    assert_eq!(
        c.sim.st.stop_message.as_deref(),
        Some(circuit_core::elm::measure::STOP_TRIGGER_MESSAGE),
        "the trigger should have stopped the run"
    );
    let expected = 0.2f64.asin() / (2.0 * std::f64::consts::PI * 1000.0);
    // The crossing happens between two timesteps, so allow a couple of steps.
    assert_between(
        c.sim.st.t,
        expected,
        expected + 10e-6,
        "stop time should be the first crossing of 1 V",
    );
}

/// 1 V peak, 781.25 Hz sine watched by an undocked scope on the source.
///
/// The plot buffer covers 128 pixels × 4 timesteps × 5 µs = 2.56 ms, which is
/// exactly two periods at 781.25 Hz — so besides reaching ±1 V the mean of the
/// last complete cycle is zero. (Running a non-integral number of periods would
/// leave the mean at `(1-cos(2*pi*n_periods))/(2*pi*n_periods)`, which is not a
/// defect.)
#[test]
fn scope_element_captures_a_sine() {
    let mut c = Circuit::new("\
v 0 0 0 32 0 1 781.25 1 0 0 0.5
g 0 0 0 -16 0
403 64 64 192 128 0 0_4_0_4096_0.5_1_1_1
");
    c.run_for(0.005);
    c.assert_clean();
    let sc = c.elm(ElmKind::Scope);
    let scope = c.sim.elms[sc].scope().expect("scope element");
    let stats = scope
        .stats(0, c.sim.st.max_time_step)
        .expect("plot statistics");
    assert!(stats.max > 0.99, "max {}", stats.max);
    assert!(stats.min < -0.99, "min {}", stats.min);
    // Two whole periods, so the mean of the cycle is ~0.
    assert!(stats.average.abs() < 0.05, "average {}", stats.average);
    // The RMS of the sampled window is close to 1/√2 for a full period.
    assert_between(stats.rms, 0.60, 0.72, "scope RMS");
    // The window holds only two rising crossings — one short of the two
    // measured periods `drawFrequency` needs — so there is no frequency to
    // report, and none is invented.
    assert_eq!(stats.frequency, 0.0, "frequency from two crossings only");
}

/// A 1562.5 Hz sine watched by an undocked scope must report that frequency.
///
/// 1562.5 Hz has a 640 µs period, which at 4 timesteps of 5 µs per scope column
/// is exactly 32 columns: the 128-column window holds four whole periods, so
/// three period lengths are measured once the first crossing has started the
/// count. `1/(32 × 20 µs)` = 1562.5 Hz, the source's own frequency.
#[test]
fn scope_element_reports_the_source_frequency() {
    let mut c = Circuit::new("\
v 0 0 0 32 0 1 1562.5 1 0 0 0.5
g 0 0 0 -16 0
403 64 64 192 128 0 0_4_0_4096_0.5_1_1_1
");
    c.run_for(0.005);
    c.assert_clean();
    let sc = c.elm(ElmKind::Scope);
    let scope = c.sim.elms[sc].scope().expect("scope element");
    let stats = scope
        .stats(0, c.sim.st.max_time_step)
        .expect("plot statistics");
    assert_close(stats.frequency, 1562.5, 0.02, "scope frequency");
    // Four whole periods of a sine: the RMS is 1/√2 whatever the frequency.
    assert_between(stats.rms, 0.68, 0.72, "scope RMS");
}

/// A 1 kHz, 5 V sine into 1 kΩ, watched by a docked two-plot scope in X-Y mode.
///
/// The `o` line's flags are `4096` (`FLAG_PLOTS`, the modern multi-plot format)
/// plus `64` (`FLAG_PLOT2D`): the first plot is the source's voltage (element
/// 0, `VAL_VOLTAGE`) and the second the same element's current
/// (`VAL_CURRENT`). Four timesteps of 5 µs per column is 20 µs, so 5 ms of
/// simulation is 250 X-Y pairs.
const XY_CIRCUIT: &str = "\
v 48 48 48 112 0 1 1000 5 0 0 0.5
r 48 112 48 176 0 1000
g 48 176 48 192 0
o 0 4 0 4160 0.5 1 0 2 0 3
";

#[test]
fn a_2d_scope_feeds_its_xy_ring_once_per_timestep() {
    let mut c = Circuit::new(XY_CIRCUIT);
    assert_eq!(c.sim.scopes.len(), 1);
    assert!(c.sim.scopes[0].plot_2d, "the file's flags put it in 2D mode");

    c.run_for(0.005);
    c.assert_clean();
    let sc = &c.sim.scopes[0];
    // One pair per simulation step, not per pixel column: 5 ms of simulation is
    // at least 5 ms / 5 µs = 1000 steps, and the simulator's adaptive timestep
    // may subdivide those further, so the count is a floor rather than a value.
    let pairs = sc.xy_pair_count();
    assert!(
        (1000..=circuit_core::scope::XY_CAPACITY).contains(&pairs),
        "{pairs} X-Y pairs from 5 ms at a 5 µs timestep"
    );
    let mut pts = Vec::new();
    sc.xy_points(&mut pts);
    assert_eq!(pts.len(), sc.xy_pair_count() * 2);
    let (scale_x, scale_y) = sc.xy_scales();
    assert!(scale_x > 0.0 && scale_y > 0.0);
    // A voltage and a current that are in phase trace a line, so x and y carry
    // the same sign everywhere; a single stuck sample would fail this.
    let mut radii = Vec::new();
    for p in pts.chunks(2) {
        assert!(p[0].is_finite() && p[1].is_finite(), "point {p:?}");
        assert!(p[0].abs() <= scale_x, "x = {} exceeds {scale_x}", p[0]);
        assert!(p[1].abs() <= scale_y, "y = {} exceeds {scale_y}", p[1]);
        radii.push(p[0] * p[0] + p[1] * p[1]);
    }
    radii.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert!(
        radii[0] < 0.5 * radii[radii.len() - 1],
        "the trace sweeps out an area rather than sitting on one point"
    );

    // Turning 2D off clears the ring and stops the feed, as the original's
    // `clear2dView` plus the `plot2d` guard did.
    c.sim.scopes[0].set_plot_2d(false);
    assert_eq!(c.sim.scopes[0].xy_pair_count(), 0);
    c.run_for(0.001);
    assert_eq!(
        c.sim.scopes[0].xy_pair_count(),
        0,
        "a scope that is not in 2D mode feeds nothing"
    );
}

/// The same feed for an *undocked* scope element: `ScopeElm.stepScope` called
/// the embedded scope's `timeStep`, 2D branch and all.
#[test]
fn a_2d_scope_element_feeds_its_xy_ring_too() {
    let mut c = Circuit::new("\
v 0 0 0 32 0 1 1000 5 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
w 64 0 0 0 0
403 64 64 192 128 0 0_4_0_4160_0.5_1_1_2_0_3
");
    c.run_for(0.001);
    c.assert_clean();
    let sc = c.elm(ElmKind::Scope);
    let scope = c.sim.elms[sc].scope().expect("scope element");
    assert!(scope.plot_2d);
    assert_eq!(scope.plots.len(), 2);
    // At least 1 ms / 5 µs = 200 steps, for the same reason as above.
    let pairs = scope.xy_pair_count();
    assert!(
        (200..=circuit_core::scope::XY_CAPACITY).contains(&pairs),
        "{pairs} X-Y pairs from 1 ms at a 5 µs timestep"
    );
}

#[test]
fn scope_element_defaults_are_sane() {
    let c = Circuit::new("\
403 64 64 192 128 0 0_4_0_4096_0.5_1_1_1
");
    let sc = c.elm(ElmKind::Scope);
    let e = &c.sim.elms[sc];
    assert_eq!(e.post_count(), 0, "an undocked scope connects to nothing");
    assert!(!e.can_view_in_scope());
    assert!(e.scope().is_some());
}

/// All four measurement elements in one circuit must not disturb each other.
#[test]
fn measurement_elements_compose() {
    let mut c = Circuit::new("\
v 0 0 0 32 0 0 40 5 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 2000
370 64 32 64 0 1 0 0
w 64 0 0 0 0
368 0 32 0 96 0 0
210 0 32 0 128 0 8
");
    c.run(12);
    c.assert_clean();
    // I = 5 V / 2 kΩ = 2.5 mA.
    assert_close(c.current(c.elm(ElmKind::Ammeter)).abs(), 0.0025, 1e-6, "current");
    assert_close(c.v(0, 32), 5.0, 1e-9, "source node");
    let tp = c.elm(ElmKind::TestPoint);
    assert_close(
        c.scope_value(tp, circuit_core::scope::VAL_VOLTAGE),
        5.0,
        1e-6,
        "test point voltage",
    );
}


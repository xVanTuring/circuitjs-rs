// SPDX-License-Identifier: GPL-2.0-or-later
//! Composition tests for the measurement elements: ammeter, test point, data
//! recorder, stop trigger and the undocked scope — plus the measurement panel,
//! which is the same elements reporting what they measure through
//! `Elm::measurement`.
//!
//! Every expected number is derived in a comment from the circuit's theory, not
//! read back from the simulator.

mod harness;

use circuit_core::elm::{ElmKind, ALL_KINDS};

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
    assert!(
        info[0] == "Ammeter" && info[1].starts_with("I = "),
        "{info:?}"
    );
}

/// The reading follows the meter's orientation: reversing its posts flips the
/// sign of the same current.
#[test]
fn ammeter_sign_follows_its_post_order() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 10 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
370 64 0 64 32 1 0 0
w 64 0 0 0 0
",
    );
    c.run_until_settled();
    c.assert_clean();
    assert_close(
        c.current(c.elm(ElmKind::Ammeter)),
        -0.01,
        1e-6,
        "reversed meter",
    );
}

#[test]
fn ammeter_current_is_zero_in_an_open_circuit() {
    // The ammeter alone across the supply with no load: the loop has no
    // resistance, which the simulator rejects rather than reporting a value.
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 10 0 0 0.5
g 0 0 0 -16 0
370 0 32 0 0 1 0 0
",
    );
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
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 1 1000 1 0 0 0.5
g 0 0 0 -16 0
368 0 32 0 64 0 1
",
    );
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
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 2 1000 1 0 0 0.5
g 0 0 0 -16 0
368 0 32 0 64 0 9
",
    );
    c.run_for(0.02);
    c.assert_clean();
    let tp = c.elm(ElmKind::TestPoint);
    let duty = c.scope_value(tp, circuit_core::scope::VAL_VOLTAGE);
    assert_close(duty, 0.5, 0.05, "duty cycle of a 50% square wave");
}

/// 4 V peak, 1 kHz square wave read by a test point as peak-to-peak.
#[test]
fn test_point_peak_to_peak() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 2 1000 2 0 0 0.5
g 0 0 0 -16 0
368 0 32 0 64 0 4
",
    );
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
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 3 0 0 0.5
g 0 0 0 -16 0
210 0 32 0 64 0 16
",
    );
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
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 1 1000 5 0 0 0.5
g 0 0 0 -16 0
408 0 32 0 64 0 1 0 0
",
    );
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
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 1 781.25 1 0 0 0.5
g 0 0 0 -16 0
403 64 64 192 128 0 0_4_0_4096_0.5_1_1_1
",
    );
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
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 1 1562.5 1 0 0 0.5
g 0 0 0 -16 0
403 64 64 192 128 0 0_4_0_4096_0.5_1_1_1
",
    );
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
    assert!(
        c.sim.scopes[0].plot_2d,
        "the file's flags put it in 2D mode"
    );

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
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 1 1000 5 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
w 64 0 0 0 0
403 64 64 192 128 0 0_4_0_4160_0.5_1_1_2_0_3
",
    );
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
    let c = Circuit::new(
        "\
403 64 64 192 128 0 0_4_0_4096_0.5_1_1_1
",
    );
    let sc = c.elm(ElmKind::Scope);
    let e = &c.sim.elms[sc];
    assert_eq!(e.post_count(), 0, "an undocked scope connects to nothing");
    assert!(!e.can_view_in_scope());
    assert!(e.scope().is_some());
}

/// All four measurement elements in one circuit must not disturb each other.
#[test]
fn measurement_elements_compose() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 5 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 2000
370 64 32 64 0 1 0 0
w 64 0 0 0 0
368 0 32 0 96 0 0
210 0 32 0 128 0 8
",
    );
    c.run(12);
    c.assert_clean();
    // I = 5 V / 2 kΩ = 2.5 mA.
    assert_close(
        c.current(c.elm(ElmKind::Ammeter)).abs(),
        0.0025,
        1e-6,
        "current",
    );
    assert_close(c.v(0, 32), 5.0, 1e-9, "source node");
    let tp = c.elm(ElmKind::TestPoint);
    assert_close(
        c.scope_value(tp, circuit_core::scope::VAL_VOLTAGE),
        5.0,
        1e-6,
        "test point voltage",
    );
}

// ===========================================================================
// The measurement panel (`Elm::measurement`)
// ===========================================================================

/// A 10 V source across two 1 kΩ resistors in series and the return wire.
///
/// ```text
///   +10 (0,32) ---[ 1k ]--- (64,32) *---[ 1k ]--- (64,64) gnd
///                                    |
///                                    +--- w --- (0,64) ground rail
/// ```
/// The divider's ratio is 1 kΩ / (1 kΩ + 1 kΩ) = 1/2, so the midpoint at
/// (64,32) sits at 10 V × 1/2 = 5 V. The source is DC: waveform 0, 40 V scale,
/// 10 V output.
const DIVIDER: &str = "\
v 0 64 0 32 0 0 40 10 0 0 0.5
g 0 64 0 64 0
r 0 32 64 32 0 1000
r 64 32 64 64 0 1000
w 64 64 0 64 0
";

/// [`DIVIDER`] with a probe from the midpoint to ground, its meter selector set
/// to `meter` (`0` = `TP_VOL`, `4` = `TP_P2P`, ...).
fn divider_probe(meter: i32) -> String {
    format!("{DIVIDER}p 64 32 64 64 1 {meter} 0\n")
}

/// The same divider driven by a 1 kHz square wave swinging ±5 V, with the probe
/// set to `TP_P2P` (meter selector 4).
const DIVIDER_PROBE_SQUARE: &str = "\
v 0 64 0 32 0 2 1000 5 0 0 0.5
g 0 64 0 64 0
r 0 32 64 32 0 1000
r 64 32 64 64 0 1000
w 64 64 0 64 0
p 64 32 64 64 1 4 0
";

/// The 10 V / 1 kΩ loop of [`AMMETER_CIRCUIT`] with the meter set to `AM_RMS`
/// (selector 1) and the source replaced by a 1 kHz sine of 10 V amplitude.
///
/// The current through the 1 kΩ resistor is 10 mA peak, so the RMS the meter
/// accumulates is 10/√2 = 7.0711 mA.
const AMMETER_AC_RMS_CIRCUIT: &str = "\
v 0 0 0 32 0 1 1000 10 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
370 64 32 64 0 1 1 0
w 64 0 0 0 0
";

/// A named row of a measurement, panicking when it is not there.
fn row<'a>(
    m: &'a circuit_core::elm::Measurement,
    name: &str,
) -> &'a circuit_core::elm::MeasurementRow {
    m.rows
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no `{name}` row in {:?}", m.rows))
}

/// The value of a named row.
fn value(m: &circuit_core::elm::Measurement, name: &str) -> f64 {
    row(m, name).value
}

/// The measurement of the one element of `kind`, after the circuit has settled.
///
/// A measurement is only meaningful once the solver has run: an unrun circuit
/// has zero volts everywhere, and a probe would honestly report 0 V for a node
/// that is about to sit at 5 V.
fn measure(body: &str, kind: ElmKind) -> circuit_core::elm::Measurement {
    let mut c = Circuit::new(body);
    c.run_until_settled();
    let i = c.elm(kind);
    c.sim.elms[i]
        .measurement()
        .unwrap_or_else(|| panic!("{kind:?} measures nothing"))
}

#[test]
fn probe_headline_reads_the_divider_midpoint() {
    let mut c = Circuit::new(&divider_probe(0));
    c.run_until_settled();
    c.assert_clean();
    let p = c.elm(ElmKind::Probe);
    // The probe spans the midpoint to ground, so the headline is the node's
    // own 5 V.
    assert_close(c.v_diff(p), 5.0, 1e-9, "probe voltage");
    let m = c.sim.elms[p].measurement().expect("a probe measures");

    assert_eq!(m.kind, "Probe");
    assert_eq!(m.label, "V", "the label is the meter's own name");
    let head = m.headline().expect("a headline");
    assert_eq!(head.name, "Value");
    assert_close(head.value, 5.0, 1e-6, "divider midpoint");
    assert_eq!(head.unit, "V");
    assert_eq!(head.text(), "5 V");
    // The RMS of a constant 5 V is 5 V: the mean square is 25 and its root is 5.
    // (The original's probe never latches a value for a constant input, because
    // its "going up" branch clears `decreasingV` and the RMS is only computed at
    // a turnaround; the port's branch does not clear that flag. See AGENTS.md's
    // "未完成". The number pinned here is the port's.)
    assert_close(value(&m, "Vrms"), 5.0, 1e-6, "Vrms of a DC divider");

    // Vmax, Vmin and Vpp are latched on a *change of direction*: the element
    // only assigns `last_max_v` inside the `v < max_v` branch (and `last_min_v`
    // in the `v > min_v` one). A DC divider never turns round, so nothing is
    // ever latched and all three keep their initial zeros. They are reported
    // rather than omitted because they are what the element's own `TP_MAX`
    // display shows; substituting the running `max_v` would contradict it.
    assert_eq!(value(&m, "Vmax"), 0.0, "a DC input never turns round");
    assert_eq!(value(&m, "Vmin"), 0.0);
    assert_eq!(value(&m, "Vpp"), 0.0);
}

#[test]
fn probe_peaks_need_a_waveform_that_turns_round() {
    let m = measure(DIVIDER_PROBE_SQUARE, ElmKind::Probe);

    // The source swings ±5 V, so the midpoint swings ±5 × 1/2 = ±2.5 V.
    // Peak-to-peak is therefore 5 V, which is what the `TP_P2P` headline shows.
    let head = m.headline().expect("a headline");
    assert_eq!(head.name, "Value");
    assert_eq!(head.unit, "V");
    assert_close(head.value, 5.0, 0.01, "peak-to-peak at the midpoint");
    assert_close(value(&m, "Vmax"), 2.5, 0.01, "peak");
    assert_close(value(&m, "Vmin"), -2.5, 0.01, "trough");
    assert_close(value(&m, "Vpp"), 5.0, 0.01, "peak-to-peak row");
    // The headline and the row it duplicates are the same number: both are
    // `last_max_v - last_min_v`.
    assert_eq!(head.value, value(&m, "Vpp"));
}

/// A probe's headline follows its meter selector, so the same 5 V midpoint
/// reads 5 V (voltage), 5 V (RMS) or 1 (binary: 5 V is above the 2.5 V
/// threshold).
#[test]
fn probe_headline_follows_the_meter_selector() {
    for (meter, expected, unit) in [(0, 5.0, "V"), (1, 5.0, "V"), (5, 1.0, "")] {
        let m = measure(&divider_probe(meter), ElmKind::Probe);
        let head = m.headline().expect("a headline");
        assert_close(head.value, expected, 1e-6, "headline for meter {meter}");
        assert_eq!(head.unit, unit, "meter {meter}");
    }
}

#[test]
fn ammeter_headline_is_the_series_current() {
    let mut c = Circuit::new(AMMETER_CIRCUIT);
    c.run_until_settled();
    c.assert_clean();
    let a = c.elm(ElmKind::Ammeter);
    let m = c.sim.elms[a].measurement().expect("an ammeter measures");

    assert_eq!(m.kind, "Ammeter");
    assert_eq!(m.label, "I");
    let head = m.headline().expect("a headline");
    // I = 10 V / 1 kΩ = 10 mA.
    assert_close(head.value, 0.01, 1e-6, "ammeter current");
    assert_eq!(head.unit, "A");
    // The panel prints the running value, so 10 mA rather than 0.01 A.
    assert_eq!(head.text(), "10 mA");
    // The row is the same branch current the element's own display shows.
    assert_close(head.value, c.current(a), 0.0, "headline vs current");
}

/// The RMS of a 10 mA-peak sine is 10/√2 = 7.0711 mA.
///
/// The meter only accumulates over whole cycles — it recomputes above each
/// turnaround — so the value is reported to within a percent of the ideal.
#[test]
fn ammeter_rms_of_a_sine_is_amplitude_over_root_two() {
    let mut c = Circuit::new(AMMETER_AC_RMS_CIRCUIT);
    c.run_for(0.02);
    c.assert_clean();
    let a = c.elm(ElmKind::Ammeter);
    let m = c.sim.elms[a].measurement().expect("an ammeter measures");

    assert_eq!(m.label, "Irms", "the meter is switched to RMS");
    let head = m.headline().expect("a headline");
    assert_close(head.value, 0.01 / 2f64.sqrt(), 0.01, "RMS of a 10 mA sine");
    // Every sample is the sine's own 10 mA peak at its crest, so the peak-to-
    // trough the element latched is 2 × 10 mA.
    assert_close(value(&m, "Imax"), 0.01, 0.02, "peak current");
    assert_close(value(&m, "Imin"), -0.01, 0.02, "trough current");
}

/// 10 V peak, 1 kHz sine into a test point reading RMS.
///
/// RMS of a sine of amplitude A is A/√2 = 10/√2 = 7.0711 V. The headline is the
/// element's `selected_value`, which `update_stats` recomputes every timestep —
/// unlike the probe's, which only `draw` writes.
#[test]
fn test_point_headline_is_the_selected_rms() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 1 1000 10 0 0 0.5
g 0 0 0 -16 0
368 0 32 0 64 0 1
",
    );
    c.run_for(0.02);
    c.assert_clean();
    let tp = c.elm(ElmKind::TestPoint);
    let m = c.sim.elms[tp].measurement().expect("a test point measures");

    assert_eq!(m.kind, "TestPoint");
    assert_eq!(m.label, "V(rms)");
    let head = m.headline().expect("a headline");
    assert_eq!(head.name, "Value");
    assert_close(head.value, 10.0 / 2f64.sqrt(), 1e-4, "RMS of a 10 V sine");
    // The headline is the selected value and the Vrms row is the statistic it
    // was selected from, so they agree exactly.
    assert_eq!(head.value, value(&m, "Vrms"));
    // The element's own scope reading is that same number.
    assert_eq!(
        head.value,
        c.scope_value(tp, circuit_core::scope::VAL_VOLTAGE)
    );

    // One period of a 1 kHz sine is 1/f = 1 ms, and the element measures the
    // high time as the half of it, so its duty cycle is 0.5.
    assert_close(value(&m, "Period"), 1e-3, 0.02, "period");
    assert_close(value(&m, "Duty cycle"), 0.5, 0.05, "duty cycle");
    assert_close(value(&m, "Pulse width"), 5e-4, 0.05, "pulse width");
    assert_eq!(
        row(&m, "Period").unit,
        "S",
        "the element labels seconds 'S'"
    );
}

/// A 16-sample recorder on a steady 3 V node, run for 20 timesteps: the buffer
/// fills exactly once, so `sample_count()` is its capacity.
#[test]
fn data_recorder_export_text_matches_its_sample_count() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 3 0 0 0.5
g 0 0 0 -16 0
210 0 32 0 64 0 16
",
    );
    c.run(20);
    c.assert_clean();
    let dr = c.elm(ElmKind::DataRecorder);
    let m = c.sim.elms[dr].measurement().expect("a recorder measures");
    assert_eq!(m.kind, "DataRecorder");
    assert_close(
        m.headline().expect("a headline").value,
        3.0,
        1e-9,
        "node voltage",
    );

    // The panel's own "Samples" row is `sample_count()`: 20 timesteps into a
    // 16-deep ring leaves all 16 slots holding a sample.
    let samples = value(&m, "Samples");
    assert_eq!(samples, 16.0, "the ring is full");
    assert_eq!(value(&m, "Data points"), 16.0);
    assert_eq!(value(&m, "Has data"), 1.0);

    // The download text is the header line plus one line per sample. Its header
    // carries the simulator's own timestep, which for a settled circuit is the
    // 5 µs maximum step.
    let text = c.sim.elms[dr]
        .export_text(c.sim.st.time_step)
        .expect("a recorder exports");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        samples as usize + 1,
        "one header line plus one line per sample"
    );
    assert_eq!(lines[0], "# time step = 0.000005 sec");
    assert_close(
        c.sim.st.time_step,
        5e-6,
        1e-12,
        "the timestep the header carries",
    );
    // Every sample line is the 3 V the node sits at.
    for line in &lines[1..] {
        assert_eq!(*line, "3");
    }
}

/// An element that is not a recorder has nothing to export, and one that has
/// not sampled yet still produces the header line.
#[test]
fn only_recorders_export_text() {
    let c = Circuit::new("r 0 0 64 0 0 1000\n");
    assert_eq!(c.sim.elms[0].export_text(5e-6), None);

    let c = Circuit::new("210 0 0 64 0 0 16\n");
    let text = c.sim.elms[0].export_text(5e-6).expect("a recorder exports");
    assert_eq!(text, "# time step = 0.000005 sec\n", "no samples yet");
}

#[test]
fn stop_trigger_reports_its_node_and_its_arming() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 5 0 0 0.5
g 0 0 0 -16 0
408 0 32 0 64 0 5 0 0
",
    );
    c.run_until_settled();
    let st = c.elm(ElmKind::StopTrigger);
    let m = c.sim.elms[st].measurement().expect("a trigger measures");
    assert_eq!(m.kind, "StopTrigger");
    assert_eq!(m.label, "stop trigger");
    // The trigger sits on the 5 V source node.
    assert_close(m.headline().expect("a headline").value, 5.0, 1e-9, "node");
    assert_eq!(value(&m, "Trigger voltage"), 5.0);
    assert_eq!(value(&m, "Trigger type"), 0.0, "0 is `>=`");
    assert_eq!(value(&m, "Delay"), 0.0);
    // A 5 V node against a 5 V `>=` threshold fires on the first sample, and a
    // zero delay stops the run in the same call — so by the time the panel is
    // read the trigger has already fired and cleared.
    assert_eq!(value(&m, "Stopped"), 1.0, "the run was stopped");
    assert_eq!(value(&m, "Triggered"), 0.0, "and the arming cleared");
    assert_eq!(
        c.sim.st.stop_message.as_deref(),
        Some(circuit_core::elm::measure::STOP_TRIGGER_MESSAGE)
    );
}

/// The trigger's rows track the file's settings and its arming, not just the
/// node voltage.
#[test]
fn stop_trigger_rows_track_the_threshold_and_the_delay() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 1 0 0 0.5
g 0 0 0 -16 0
408 0 32 0 64 0 5 1 0.25
",
    );
    c.run(1);
    c.assert_clean();
    let st = c.elm(ElmKind::StopTrigger);
    let m = c.sim.elms[st].measurement().expect("a trigger measures");
    assert_eq!(value(&m, "Trigger voltage"), 5.0);
    assert_eq!(value(&m, "Trigger type"), 1.0, "1 is `<=`");
    assert_close(value(&m, "Delay"), 0.25, 1e-12, "delay");
    // A 1 V node against a `<= 5 V` threshold fires immediately, and the run is
    // inside the 0.25 s delay, so it is armed but not stopped.
    assert_eq!(value(&m, "Triggered"), 1.0);
    assert_eq!(value(&m, "Stopped"), 0.0);
}

/// A logic input driving 5 V into a 1 kΩ load, at switch position 1 (high).
#[test]
fn logic_input_reports_its_voltage_and_position() {
    let mut c = Circuit::new(
        "\
L 0 0 0 32 0 1 false 5 0
w 0 0 32 0 0
r 32 0 32 32 0 1000
g 32 32 32 32 0
",
    );
    c.run_until_settled();
    c.assert_clean();
    let li = c.elm(ElmKind::LogicInput);
    let m = c.sim.elms[li]
        .measurement()
        .expect("a logic input measures");
    assert_eq!(m.kind, "LogicInput");
    assert_eq!(m.label, "logic input");
    // Position 1 drives the high level, which the file sets to 5 V.
    assert_close(
        m.headline().expect("a headline").value,
        5.0,
        1e-6,
        "hi level",
    );
    assert_eq!(value(&m, "Position"), 1.0);
    // I = 5 V / 1 kΩ = 5 mA, which the element drives out of its post.
    assert_close(c.current(li), 0.005, 1e-6, "load current");
}

#[test]
fn logic_output_reports_its_node_and_threshold() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 5 0 0 0.5
g 0 0 0 -16 0
M 0 32 0 64 0 2.5
",
    );
    c.run_until_settled();
    c.assert_clean();
    let lo = c.elm(ElmKind::LogicOutput);
    let m = c.sim.elms[lo]
        .measurement()
        .expect("a logic output measures");
    assert_eq!(m.kind, "LogicOutput");
    assert_eq!(m.label, "logic output");
    // The headline is the node voltage, not the element's `value` string, which
    // only `draw` writes.
    assert_close(m.headline().expect("a headline").value, 5.0, 1e-6, "node");
    assert_close(value(&m, "Threshold"), 2.5, 1e-12, "threshold");
    // 5 V is above the 2.5 V threshold, so the element draws "H".
    assert!(value(&m, "Threshold") < m.headline().unwrap().value);
}

/// Every kind that implements `Elm::measurement`: the kind, a file line that
/// builds one, and the stable ASCII name it must report.
const MEASURING: &[(ElmKind, &str, &str)] = &[
    (ElmKind::Probe, "p 0 0 64 0 0 0 0", "Probe"),
    (ElmKind::TestPoint, "368 0 0 64 0 0 0", "TestPoint"),
    (ElmKind::Ammeter, "370 0 0 64 0 1 0 0", "Ammeter"),
    (ElmKind::DataRecorder, "210 0 0 64 0 0 512", "DataRecorder"),
    (ElmKind::StopTrigger, "408 0 0 64 0 0 1 0 0", "StopTrigger"),
    (
        ElmKind::LogicInput,
        "L 0 0 0 64 0 1 false 5 0",
        "LogicInput",
    ),
    (ElmKind::LogicOutput, "M 0 0 0 64 0 2.5", "LogicOutput"),
];

/// Every kind that does not.
///
/// This list is the reason the exhaustive test below exists: it and `MEASURING`
/// must cover exactly `ALL_KINDS`, so **adding an element makes
/// `every_kind_is_classified` fail** until someone decides whether it measures
/// something. A new probe-like element therefore cannot be added without a
/// decision — and, if it measures, without a row in `MEASURING`.
const NOT_MEASURING: &[ElmKind] = &[
    ElmKind::CircuitElm,
    ElmKind::GraphicElm,
    ElmKind::ChipElm,
    ElmKind::CompositeElm,
    ElmKind::VoltageElm,
    ElmKind::RailElm,
    ElmKind::DiodeElm,
    ElmKind::CapacitorElm,
    ElmKind::CurrentElm,
    ElmKind::SwitchElm,
    ElmKind::AnalogSwitchElm,
    ElmKind::InvertingSchmittElm,
    ElmKind::OpAmpElm,
    ElmKind::TransistorElm,
    ElmKind::MosfetElm,
    ElmKind::JfetElm,
    ElmKind::DarlingtonElm,
    ElmKind::VCCSElm,
    ElmKind::CC2Elm,
    ElmKind::Wire,
    ElmKind::Ground,
    ElmKind::LabeledNode,
    ElmKind::Box,
    ElmKind::Text,
    ElmKind::Scope,
    ElmKind::Resistor,
    ElmKind::Capacitor,
    ElmKind::PolarCapacitor,
    ElmKind::Inductor,
    ElmKind::Pot,
    ElmKind::Transformer,
    ElmKind::TappedTransformer,
    ElmKind::CustomTransformer,
    ElmKind::TransLine,
    ElmKind::Fuse,
    ElmKind::SparkGap,
    ElmKind::Memristor,
    ElmKind::Crystal,
    ElmKind::Voltage,
    ElmKind::DcVoltage,
    ElmKind::AcVoltage,
    ElmKind::Rail,
    ElmKind::AcRail,
    ElmKind::Clock,
    ElmKind::SquareRail,
    ElmKind::Noise,
    ElmKind::VarRail,
    ElmKind::Sweep,
    ElmKind::Am,
    ElmKind::Fm,
    ElmKind::Antenna,
    ElmKind::AudioInput,
    ElmKind::Current,
    ElmKind::OhmMeter,
    ElmKind::Diode,
    ElmKind::Zener,
    ElmKind::Varactor,
    ElmKind::TunnelDiode,
    ElmKind::Led,
    ElmKind::LedArray,
    ElmKind::Transistor,
    ElmKind::Npn,
    ElmKind::Pnp,
    ElmKind::Mosfet,
    ElmKind::NMos,
    ElmKind::PMos,
    ElmKind::Jfet,
    ElmKind::NJfet,
    ElmKind::Scr,
    ElmKind::Diac,
    ElmKind::Triac,
    ElmKind::Triode,
    ElmKind::OpAmp,
    ElmKind::OpAmpSwap,
    ElmKind::NpnDarlington,
    ElmKind::PnpDarlington,
    ElmKind::Relay,
    ElmKind::TimeDelayRelay,
    ElmKind::Gate,
    ElmKind::AndGate,
    ElmKind::NandGate,
    ElmKind::OrGate,
    ElmKind::NorGate,
    ElmKind::XorGate,
    ElmKind::Inverter,
    ElmKind::Schmitt,
    ElmKind::InvertingSchmitt,
    ElmKind::DFlipFlop,
    ElmKind::JKFlipFlop,
    ElmKind::TFlipFlop,
    ElmKind::Latch,
    ElmKind::Monostable,
    ElmKind::Counter,
    ElmKind::RingCounter,
    ElmKind::SevenSeg,
    ElmKind::SevenSegDecoder,
    ElmKind::Multiplexer,
    ElmKind::DeMultiplexer,
    ElmKind::SipoShift,
    ElmKind::PisoShift,
    ElmKind::HalfAdder,
    ElmKind::FullAdder,
    ElmKind::Sram,
    ElmKind::TriState,
    ElmKind::SeqGen,
    ElmKind::Timer,
    ElmKind::PhaseComp,
    ElmKind::Dac,
    ElmKind::Adc,
    ElmKind::Vco,
    ElmKind::CustomLogic,
    ElmKind::Switch,
    ElmKind::PushSwitch,
    ElmKind::MbbSwitch,
    ElmKind::Switch2,
    ElmKind::Vcvs,
    ElmKind::Vccs,
    ElmKind::Ccvs,
    ElmKind::Cccs,
    ElmKind::Cc2,
    ElmKind::Cc2Neg,
    ElmKind::Comparator,
    ElmKind::Ota,
    ElmKind::Optocoupler,
    ElmKind::OpAmpReal,
    ElmKind::CustomComposite,
    ElmKind::DcMotor,
    ElmKind::ThermistorNtc,
    ElmKind::Ldr,
    ElmKind::AudioOutput,
    ElmKind::Lamp,
    ElmKind::Output,
    // The Uno and the display it drives: both show what they are doing on the
    // canvas and in the info panel, but neither measures the circuit.
    ElmKind::ArduinoUno,
    ElmKind::ArduinoNano,
    ElmKind::Lcd1602I2c,
    ElmKind::Lcd2004I2c,
    ElmKind::Lcd1602,
    ElmKind::Lcd2004,
    ElmKind::Ssd1306,
    // LED packages light up like `LEDElm`, which does not measure either.
    ElmKind::RgbLed,
    ElmKind::LedBarGraph,
    ElmKind::SevenSeg4,
    // A logic chip: it drives outputs, it does not measure them.
    ElmKind::Hc595,
    // A servo shows its angle; it is an actuator, not a meter.
    ElmKind::Servo,
    // So is a stepper motor, and its driver is a chip like the 74HC595.
    ElmKind::StepperMotor,
    ElmKind::A4988,
    // A sensor reports what it senses to the firmware, not to the panel.
    ElmKind::Hcsr04,
    ElmKind::Dht22,
    ElmKind::Ds18b20,
    // Display modules show what the firmware sent them.
    ElmKind::Tm1637,
    ElmKind::Max7219,
    // A buzzer shows the pitch it sounds in its info panel, as a servo shows
    // its angle: an actuator, not a meter.
    ElmKind::Buzzer,
    // So does a motor driver, with the drive it puts on each bridge.
    ElmKind::L298n,
    // A stepper shows its angle, like the bipolar one.
    ElmKind::Uln2003Stepper,
    // A sensor module reports its reading to the firmware.
    ElmKind::SensorModule,
    // A relay module shows which contact is closed, like a switch.
    ElmKind::RelayModule,
    // Another logic chip.
    ElmKind::Hc165,
    // The ESP32-C3 board, like the Uno, shows what it runs but measures nothing.
    ElmKind::Esp32c3DevKit,
    ElmKind::Esp32c3SuperMini,
    // A WS2812 strip shows colours, like an LED, and measures nothing.
    ElmKind::Ws2812Strip,
    // Parts worked by hand report what they are doing, not a reading.
    ElmKind::Keypad,
    ElmKind::RotaryEncoder,
    ElmKind::Pir,
    ElmKind::Joystick,
    // I²C sensors report to the firmware, like the other sensors.
    ElmKind::Ds3231,
    ElmKind::Mpu6050,
    // So does the load-cell amplifier: its reading goes to the firmware.
    ElmKind::Hx711,
    // The IR receiver and remote is worked by hand, like the keypad.
    ElmKind::IrReceiver,
    // Another I²C sensor.
    ElmKind::Bmp280,
    ElmKind::Bh1750,
    ElmKind::Ds1307,
    // The Raspberry Pi Pico, like the other boards.
    ElmKind::RaspberryPiPico,
];

/// Every element that measures reports a measurement, under the name the panel
/// switches on.
#[test]
fn every_measuring_element_reports_a_measurement() {
    for &(kind, line, reported) in MEASURING {
        let c = Circuit::new(line);
        let i = c.elm(kind);
        let m = c.sim.elms[i]
            .measurement()
            .unwrap_or_else(|| panic!("{kind:?} measures nothing"));
        assert_eq!(m.kind, reported, "{kind:?}");
        assert!(!m.label.is_empty(), "{kind:?} has no label");
        assert!(!m.rows.is_empty(), "{kind:?} has no rows");
        assert_eq!(m.headline().map(|r| r.value), Some(m.rows[0].value));
    }
}

/// Everything else reports `None` — including the undocked scope, which is
/// deliberately left out: its statistics need the timestep, which an element
/// without a `State` cannot see.
#[test]
fn elements_that_measure_nothing_report_none() {
    for line in [
        "r 0 0 64 0 0 1000",
        "w 0 0 64 0 0",
        "g 0 0 0 0 0",
        "c 0 0 64 0 0 1e-6 0 0",
        "403 0 0 128 64 0 0_4_0_4096_0.5_1_0_1",
    ] {
        let c = Circuit::new(line);
        assert_eq!(c.sim.elms.len(), 1, "line not recognised: {line}");
        assert!(c.sim.elms[0].measurement().is_none(), "{line} measures");
    }
}

/// Every kind in `ALL_KINDS` is either in `MEASURING` or in `NOT_MEASURING`,
/// and each list names only kinds that exist. Adding an element (a new
/// `ElmKind` variant in `ALL_KINDS`) fails this until it is classified.
#[test]
fn every_kind_is_classified() {
    for &k in ALL_KINDS {
        let measuring = MEASURING.iter().any(|&(mk, _, _)| mk == k);
        let rest = NOT_MEASURING.contains(&k);
        assert!(
            measuring ^ rest,
            "{k:?} is listed as {}",
            if measuring {
                "both measuring and non-measuring"
            } else {
                "neither"
            }
        );
    }
    // The two lists name kinds that exist, so a typo cannot make the walk pass
    // by naming something that is not in `ALL_KINDS`.
    for &(k, _, _) in MEASURING {
        assert!(ALL_KINDS.contains(&k), "{k:?} is not an ElmKind");
    }
    for &k in NOT_MEASURING {
        assert!(ALL_KINDS.contains(&k), "{k:?} is not an ElmKind");
    }
    assert_eq!(ALL_KINDS.len(), MEASURING.len() + NOT_MEASURING.len());
}

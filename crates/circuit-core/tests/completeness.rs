// SPDX-License-Identifier: GPL-2.0-or-later
//! Whole-corpus coverage, plus composition tests for the elements that close
//! out the port: the make-before-break switch (416) and the crystal (412).
//!
//! A port of the corresponding CircuitJS1 classes (Copyright (C) Paul Falstad
//! and Iain Sharp); these tests drive the port's public interface only.

mod harness;

use std::f64::consts::PI;

use circuit_core::elm::registry;
use circuit_core::elm::ElmKind;
use circuit_core::models::escape;
use harness::{assert_between, assert_close, bundled_circuits, Circuit};

/// An AC rail: `R x y x2 y2 flags waveform frequency maxV bias phase duty`.
fn ac_rail(x: i32, y: i32, freq: f64, amplitude: f64) -> String {
    format!("R {x} {y} {x} {} 0 1 {freq} {amplitude} 0 0 0.5", y - 64)
}

// ===========================================================================
// The bundled corpus
// ===========================================================================

/// Is this line one of the file's directives rather than an element?
fn is_directive(tint: i32) -> bool {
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
            || x == '&' as i32
    ) || matches!(tint, 32 | 34 | 38)
}

/// The element's dump type, or `None` for a directive or blank line.
fn element_type(line: &str) -> Option<i32> {
    let first = line.split_whitespace().next()?;
    let tint = if first.chars().all(|c| c.is_ascii_digit()) {
        first.parse::<i32>().ok()?
    } else {
        first.chars().next()? as i32
    };
    if is_directive(tint) {
        None
    } else {
        Some(tint)
    }
}

/// Every circuit in the bundled corpus must load with all of its element lines
/// recognised, analyse, and run without stopping or producing a NaN.
///
/// The "all lines recognised" half is what caught the last unported type: a
/// dump type the registry does not know is dropped silently, so a circuit can
/// look healthy while missing an element.
#[test]
fn every_bundled_circuit_loads_completely_and_runs_clean() {
    let circuits = bundled_circuits();
    assert!(
        circuits.len() > 300,
        "expected the full bundled corpus, found {} files",
        circuits.len()
    );

    let mut unported: Vec<(String, i32)> = Vec::new();
    let mut no_elements: Vec<String> = Vec::new();
    let mut ran = 0usize;
    let mut energised = 0usize;

    for (name, text) in &circuits {
        for line in text.lines() {
            if let Some(tint) = element_type(line) {
                if !registry::is_ported(tint) {
                    unported.push((name.clone(), tint));
                }
            }
        }

        let mut c = Circuit::from_text(text);
        if c.sim.elms.is_empty() {
            // `blank.txt` is an options line and nothing else; there is no
            // circuit there to run.
            no_elements.push(name.clone());
            continue;
        }
        ran += 1;
        c.run(500);
        c.assert_clean();
        if c.sim.st.node_voltages.iter().any(|v| v.abs() > 1e-9) {
            energised += 1;
        }
    }

    assert!(
        unported.is_empty(),
        "{} element lines use unported dump types, e.g. {:?}",
        unported.len(),
        &unported[..unported.len().min(5)]
    );
    assert!(
        no_elements.len() <= 1,
        "these files produced no elements at all: {no_elements:?}"
    );
    assert!(ran > 300, "only {ran} circuits had any elements");
    // Guards against a solver regression that silently returns all zeros: the
    // overwhelming majority of the corpus is powered.
    assert!(
        energised * 10 > ran * 9,
        "only {energised} of {ran} circuits ended with a non-zero node voltage"
    );
}

// ===========================================================================
// MBBSwitchElm (dump type 416)
// ===========================================================================

/// One MBB switch in a circuit that can tell its four positions apart.
///
/// Each pole is fed from its own rail through a resistor, and the common post
/// is loaded by a third resistor to ground:
///
/// ```text
///   10 V --[1k]-- pole 1 --.
///                           >-- common --[1k]-- ground
///   20 V --[3k]-- pole 2 --'
/// ```
///
/// With a single pole closed the common node is a plain divider and the other
/// pole carries nothing, so it sits at its rail's full voltage. With both poles
/// closed all three resistors meet at one node, which solves to
/// `(10/1k + 20/3k) / (1/1k + 1/1k + 1/3k) = 50/7 ≈ 7.142857 V`.
fn mbb_circuit(position: i32) -> Circuit {
    Circuit::new(&format!(
        "R 192 -48 192 -80 0 0 40 10 0 0 0.5\n\
         r 192 -16 192 -48 0 1000\n\
         R 192 48 192 80 0 0 40 20 0 0 0.5\n\
         r 192 16 192 48 0 3000\n\
         416 64 0 192 0 0 {position} false 0\n\
         r 64 0 64 64 0 1000\n\
         g 64 64 64 96 0\n"
    ))
}

#[test]
fn mbb_position_selects_the_poles_that_are_connected() {
    // pole 1, both, pole 2, both. The common post always sits at the connected
    // pole's potential, which is 5 V for either single pole.
    let expected = [
        (0, 5.0, 20.0, 5.0),
        (1, 50.0 / 7.0, 50.0 / 7.0, 50.0 / 7.0),
        (2, 10.0, 5.0, 5.0),
        (3, 50.0 / 7.0, 50.0 / 7.0, 50.0 / 7.0),
    ];
    for (position, v_pole1, v_pole2, v_common) in expected {
        let mut c = mbb_circuit(position);
        c.run_until_settled();
        c.assert_clean();
        assert_close(
            c.v(192, -16),
            v_pole1,
            1e-6,
            &format!("position {position}: pole 1"),
        );
        assert_close(
            c.v(192, 16),
            v_pole2,
            1e-6,
            &format!("position {position}: pole 2"),
        );
        assert_close(
            c.v(64, 0),
            v_common,
            1e-6,
            &format!("position {position}: the common post follows the closed pole"),
        );

        // The rail-to-pole resistors make the connection explicit. Element 1 is
        // the 1 k resistor feeding pole 1 and element 3 the 3 k one feeding
        // pole 2, so an unconnected pole carries no current at all.
        let both = position == 1 || position == 3;
        let i1 = c.current(1);
        let i2 = c.current(3);
        if both {
            assert_close(
                i1,
                (v_pole1 - 10.0) / 1000.0,
                1e-6,
                &format!("position {position}: pole 1 carries current"),
            );
            assert_close(
                i2,
                (v_pole2 - 20.0) / 3000.0,
                1e-6,
                &format!("position {position}: pole 2 carries current"),
            );
        } else if position == 0 {
            assert_close(i2, 0.0, 1e-12, "position 0: pole 2 is open");
            assert_close(
                i1,
                (5.0 - 10.0) / 1000.0,
                1e-6,
                "position 0: pole 1 feeds the load",
            );
        } else {
            assert_close(i1, 0.0, 1e-12, "position 2: pole 1 is open");
            assert_close(
                i2,
                (5.0 - 20.0) / 3000.0,
                1e-6,
                "position 2: pole 2 feeds the load",
            );
        }
        assert_eq!(
            (c.v(192, -16) - c.v(192, 16)).abs() < 1e-9,
            both,
            "position {position}: the poles are only at the same potential when both are closed"
        );
    }
}

#[test]
fn mbb_switch_group_is_stored_and_edited() {
    // The group number is part of the save format and of the edit dialog; the
    // element-list walk that moves the whole group is not reachable from
    // `Elm::toggle` (see the note on the struct).
    let mut c = mbb_circuit(0);
    let idx = c.elm(ElmKind::MbbSwitch);
    let row = c.sim.elms[idx].edit_info(1).expect("Switch Group row");
    assert_eq!(row.name, "Switch Group");
    let mut ei = row.clone();
    ei.value = 3.0;
    c.sim.elms[idx].set_edit_value(1, &ei, &mut c.sim.st);
    let line = c
        .dump()
        .lines()
        .find(|l| l.starts_with("416 "))
        .map(|l| l.to_string())
        .expect("the switch did not survive the dump");
    assert!(
        line.ends_with(" 0 false 3"),
        "group number not saved: {line}"
    );
    c.reload();
    let idx = c.elm(ElmKind::MbbSwitch);
    assert_eq!(c.sim.elms[idx].edit_info(1).unwrap().value, 3.0);
}

// ===========================================================================
// CrystalElm (dump type 412)
// ===========================================================================

/// Motional resistance of the test crystal, in ohms.
const CRYSTAL_R: f64 = 6.4;
/// Sense resistor between the drive and the crystal, in ohms.
const SENSE_R: f64 = 1000.0;

/// A 412 line for a crystal with the given parameters.
///
/// The children are serialised exactly as `CompositeElm.dumpElements` writes
/// them: the type and the (0, 0) coordinates are dropped, and the spaces inside
/// a child are escaped, which is what `escape` does.
fn crystal_line(parallel: f64, series: f64, inductance: f64) -> String {
    let children = [
        // 'c' flags capacitance voltdiff initialVoltage
        format!("0 {parallel} 0 0"),
        format!("0 {series} 0 0"),
        // 'l' flags inductance current
        format!("0 {inductance} 0"),
        // 'r' flags resistance
        format!("0 {CRYSTAL_R}"),
    ];
    let body: Vec<String> = children.iter().map(|c| escape(c)).collect();
    format!("412 0 64 0 192 1 {}", body.join(" "))
}

/// A 1 V AC rail driving the crystal through a 1 k sense resistor, grounded at
/// the crystal's far post.
///
/// The sense resistor is not just for measuring: a capacitor sitting straight
/// across an ideal source makes the trapezoidal companion model's current
/// alternate sign every timestep (its pole is at -1), which would swamp any
/// current reading. With the resistor in between, the terminal voltage is
/// `|Z| / |R_sense + Z|` — the crystal's impedance scaled by the divider.
fn crystal_circuit(freq: f64, parallel: f64, series: f64, inductance: f64) -> Circuit {
    Circuit::new(&format!(
        "{}\nr 0 0 0 64 0 {SENSE_R}\n{}\ng 0 192 0 224 0\n",
        ac_rail(0, 0, freq, 1.0),
        crystal_line(parallel, series, inductance)
    ))
}

/// Apply an edit row to the crystal, as the properties dialog would.
fn edit_crystal(c: &mut Circuit, row: usize, value: f64) {
    let idx = c.elm(ElmKind::Crystal);
    let mut ei = c.sim.elms[idx]
        .edit_info(row)
        .unwrap_or_else(|| panic!("crystal has no edit row {row}"));
    ei.value = value;
    c.sim.elms[idx].set_edit_value(row, &ei, &mut c.sim.st);
    c.sim.analyze_circuit();
}

/// Amplitude of the crystal's terminal voltage over one drive period.
fn amplitude_over_one_period(c: &mut Circuit, freq: f64) -> f64 {
    let stop = c.sim.st.t + 1.0 / freq;
    let mut lo = f64::MAX;
    let mut hi = f64::MIN;
    while c.sim.st.t < stop {
        c.run(1);
        let v = c.v(0, 64);
        lo = lo.min(v);
        hi = hi.max(v);
    }
    (hi - lo) / 2.0
}

/// Terminal-voltage amplitude in the settled state.
fn crystal_voltage(freq: f64, parallel: f64, series: f64, inductance: f64) -> f64 {
    let mut c = crystal_circuit(freq, parallel, series, inductance);
    // The slowest transient is the motional branch's `2L/R`, about 1.6 ms here;
    // a dozen of those settle the burst.
    let settle = (12.0 * 2.0 * inductance / CRYSTAL_R).max(0.02);
    c.run_for(settle);
    c.assert_clean();
    amplitude_over_one_period(&mut c, freq)
}

/// Crystal parameters chosen so that the motional series resonance is 2 kHz
/// with a quality factor of 10, which keeps the transient short enough to
/// simulate: `Q = sqrt(L/C)/R` and `f = 1/(2*pi*sqrt(L*C))`.
fn test_crystal() -> (f64, f64, f64) {
    const F_SERIES: f64 = 2000.0;
    const Q: f64 = 10.0;
    let inductance = Q * CRYSTAL_R / (2.0 * PI * F_SERIES);
    let series = 1.0 / (inductance * (2.0 * PI * F_SERIES).powi(2));
    (F_SERIES, series, inductance)
}

#[test]
fn crystal_dump_round_trip_is_idempotent() {
    let (_, series, inductance) = test_crystal();
    let mut c = crystal_circuit(2000.0, series, series, inductance);
    assert_eq!(c.count(ElmKind::Crystal), 1, "the 412 line was not built");
    let d1 = c.dump();
    c.reload();
    let d2 = c.dump();
    assert_eq!(d1, d2, "crystal dump is not idempotent");
    let line = d1
        .lines()
        .find(|l| l.starts_with("412 "))
        .expect("no crystal line");
    // Five header tokens (`412 x y x2 y2 flags`) plus one token per child.
    assert_eq!(line.split_whitespace().count(), 10, "{line}");
    // The four child values survive the round trip: a holder capacitor, the
    // motional capacitor, the inductor and the resistor.
    assert!(line.contains(&format!("0\\s{series}\\s0\\s0")), "{line}");
    assert!(line.contains(&format!("0\\s{inductance}\\s0")), "{line}");
    assert!(line.contains(&format!("0\\s{CRYSTAL_R}")), "{line}");
}

/// The series resonance sits where `f = 1/(2*pi*sqrt(L*C_s))` says.
///
/// The holder capacitance in parallel pulls the impedance minimum a hair below
/// that (by of order `C_s/C_p` times `f/(2Q²)`, here a few parts per million),
/// and the drive is far too coarse to see it, so `f_s` is the expectation.
#[test]
fn crystal_series_resonance_is_one_over_two_pi_sqrt_lc() {
    let (f_series, series, inductance) = test_crystal();
    // Equal capacitors put the anti-resonance a factor sqrt(2) above the series
    // resonance; see the parallel test below.
    let parallel = series;

    let mut measured: Vec<(f64, f64)> = Vec::new();
    for k in -3..=3 {
        let f = f_series * 2f64.powf(k as f64 / 2.0);
        measured.push((f, crystal_voltage(f, parallel, series, inductance)));
    }
    let peak = measured
        .iter()
        .cloned()
        .fold((0.0, f64::MAX), |acc, m| if m.1 < acc.1 { m } else { acc });
    assert!(
        (peak.0 - f_series).abs() < f_series * 0.01,
        "impedance minimum found at {} Hz, expected {f_series} Hz; sweep = {measured:?}",
        peak.0
    );
    // The neighbours are half an octave away and an order of magnitude up.
    for (f, v) in &measured {
        if (*f - f_series).abs() > f_series * 0.01 {
            assert!(
                *v > peak.1 * 3.0,
                "voltage at {f} Hz ({v}) is not well above the resonance ({})",
                peak.1
            );
        }
    }
    // The anti-resonance is the other extremum: sqrt(2) * f_s.
    let at_anti = crystal_voltage(f_series * 2f64.sqrt(), parallel, series, inductance);
    assert!(
        at_anti > peak.1 * 20.0,
        "the anti-resonance should be a much higher impedance: {at_anti} vs {}",
        peak.1
    );

    // Editing the series capacitance to four times its value must halve the
    // resonance, `f = 1/(2*pi*sqrt(L*C))`: the parameter has to reach the
    // composite's children, which is what `initCrystal` is for.
    let mut c = crystal_circuit(f_series, parallel, series, inductance);
    let settle = (12.0 * 2.0 * inductance / CRYSTAL_R).max(0.02);
    c.run_for(settle);
    c.assert_clean();
    let before = amplitude_over_one_period(&mut c, f_series);
    edit_crystal(&mut c, 1, series * 4.0);
    // The edit moves the operating point, so let the new one settle before
    // measuring; the terminal voltage at a series resonance is a *minimum*, so
    // losing the resonance at this frequency raises it.
    c.run_for(settle);
    let after = amplitude_over_one_period(&mut c, f_series);
    assert!(
        after > before * 3.0,
        "after quadrupling the series capacitance the old resonance should be far \
         off frequency: {before} -> {after}"
    );

    // A fresh circuit at the new resonance agrees with the halved prediction.
    let new_f = f_series / 2.0;
    let at_new_peak = crystal_voltage(new_f, parallel, series * 4.0, inductance);
    let at_old_peak = crystal_voltage(f_series, parallel, series * 4.0, inductance);
    assert!(
        at_old_peak > at_new_peak * 3.0,
        "the edited crystal should resonate at {new_f} Hz, not {f_series}: \
         {at_new_peak} vs {at_old_peak}"
    );
}

/// The anti-resonance is the maximum of `|Z|`, at `f_p = f_s*sqrt(1 + C_s/C_p)`.
#[test]
fn crystal_parallel_capacitance_moves_the_anti_resonance() {
    let (f_series, series, inductance) = test_crystal();
    let parallel = series;
    let f_parallel = f_series * (1.0 + series / parallel).sqrt();
    assert_close(f_parallel, f_series * 2f64.sqrt(), 1e-12, "baseline f_p");
    assert_between(f_parallel, 2820.0, 2840.0, "baseline anti-resonance");

    let at_resonance = crystal_voltage(f_series, parallel, series, inductance);
    let at_anti = crystal_voltage(f_parallel, parallel, series, inductance);
    assert!(
        at_anti > at_resonance * 20.0,
        "the anti-resonance should be a much higher impedance: {at_anti} vs {at_resonance}"
    );

    // Quartering the holder capacitance pushes the anti-resonance up to
    // sqrt(5) * f_s, so the old peak collapses ...
    let smaller = parallel / 4.0;
    let new_f_parallel = f_series * (1.0 + series / smaller).sqrt();
    assert_close(new_f_parallel, f_series * 5f64.sqrt(), 1e-12, "edited f_p");
    assert_between(new_f_parallel, 4470.0, 4480.0, "edited anti-resonance");
    let old_peak_after_edit = crystal_voltage(f_parallel, smaller, series, inductance);
    assert!(
        at_anti > old_peak_after_edit * 3.0,
        "the old anti-resonance should no longer peak: {at_anti} -> {old_peak_after_edit}"
    );

    // ... and the new one appears where the formula says.
    let new_peak = crystal_voltage(new_f_parallel, smaller, series, inductance);
    assert!(
        new_peak > old_peak_after_edit * 3.0,
        "the anti-resonance should have moved to {new_f_parallel} Hz: \
         {new_peak} vs {old_peak_after_edit}"
    );

    // The same move through the element's own edit row.
    let mut c = crystal_circuit(f_parallel, parallel, series, inductance);
    let settle = (12.0 * 2.0 * inductance / CRYSTAL_R).max(0.02);
    c.run_for(settle);
    c.assert_clean();
    let before = amplitude_over_one_period(&mut c, f_parallel);
    edit_crystal(&mut c, 0, smaller);
    // Settle again before measuring: the anti-resonance is a *maximum* of the
    // impedance, so moving it away from this frequency lowers the voltage.
    c.run_for(settle);
    let after = amplitude_over_one_period(&mut c, f_parallel);
    assert!(
        before > after * 3.0,
        "editing the parallel capacitance should move the anti-resonance away \
         from {f_parallel} Hz: {before} -> {after}"
    );
}

// ===========================================================================
// Scope timebase
// ===========================================================================

/// A scope line loads the speed it was saved with, and samples with it.
#[test]
fn a_scope_line_keeps_the_speed_it_was_saved_with() {
    // Element 0 is the rail, loaded by a 1 k resistor to ground; the scope
    // watches its voltage.
    let text = format!(
        "{}\nr 0 0 0 64 0 1000\ng 0 64 0 96 0\no 0 4 0 4096 1 1 0 1\n",
        ac_rail(0, 0, 1000.0, 1.0)
    );
    let mut c = Circuit::from_text(&text);
    assert_eq!(c.sim.scopes.len(), 1, "the scope line was not read");
    assert_eq!(
        c.sim.scopes[0].plots[0].scope_plot_speed, 4,
        "the plot must sample every fourth timestep"
    );
    let count = c.sim.scopes[0].plots[0].scope_point_count;
    assert!(
        count >= 1 && count.is_power_of_two(),
        "ring-buffer size {count} cannot be masked"
    );

    // One sample per four timesteps: with the first timestep at t = 5 µs and a
    // 20 µs sampling interval the ring advances on timesteps 4, 8, ..., 100,
    // i.e. 100 / 4 = 25 times.
    c.run(100);
    c.assert_clean();
    assert_eq!(
        c.sim.scopes[0].plots[0].ptr, 25,
        "sample count after 100 steps"
    );
}

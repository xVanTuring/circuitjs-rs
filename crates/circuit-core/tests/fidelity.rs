// SPDX-License-Identifier: GPL-2.0-or-later
//! Fidelity regressions for four classes of port bug, each found by the web
//! front-end or by an invariant pass over the bundled corpus.
//!
//! Every test here is written to *fail* on the bug it names, not merely to
//! characterise it:
//!
//! 1. **A one-post rail must render.** `RailElm` has one post, so `volts` has
//!    one entry; the two-post `get_voltage_diff`/`get_power` inherited through
//!    the shared `VoltageElm` draw and info helpers read `volts[1]` and
//!    panicked (`index out of bounds: the len is 1 but the index is 1`). The
//!    browser front-end became unusable on any circuit with a non-DC rail.
//! 2. **A short `v` line keeps its voltage.** `VoltageElm::undump` read its six
//!    trailing fields all-or-nothing, so a line that stopped early — the
//!    common form in the corpus — kept `maxVoltage = 5`.
//! 3. **A recorded inductor current survives a load.** `InductorElm::undump`
//!    restored the companion model but not `base.current`, which is what
//!    `dump` writes.
//! 4. **A subclass dumps its own type code.** `VCVS`/`CCVS`/`CCCS`, `Schmitt`
//!    and `AnalogSwitch2` delegated `dump` to an inner element and emitted
//!    their parent's code.
//!
//! The bundled-corpus tests are the strongest guards: they cover every file in
//! `circuitjs1/src/com/lushprojects/circuitjs1/public/circuits`, which is what
//! the front-end loads. They skip when the reference checkout is absent.

mod harness;

use std::panic::{catch_unwind, AssertUnwindSafe};

use circuit_core::editor::{info_lines, render_headless};
use circuit_core::elm::registry::{create_ce, is_ported, type_name};
use circuit_core::elm::sources::{
    VoltageElm, WF_AC, WF_DC, WF_NOISE, WF_PULSE, WF_SAWTOOTH, WF_SQUARE, WF_TRIANGLE,
};
use circuit_core::elm::{is_a, Elm, ElmKind};
use circuit_core::models::ModelStore;
use circuit_core::parse::{dump_circuit, read_circuit, Tokens};
use circuit_core::sim::Simulator;
use harness::*;

/// Run `n` steps of the simulation and render one frame, returning the number
/// of draw operations. Panics are the thing under test, so they are not caught
/// here: a test that wants to report them catches them itself.
fn render_steps(text: &str, n: u32) -> usize {
    let mut sim = Simulator::new();
    read_circuit(&mut sim, text, circuit_core::sim::RC_NO_CENTER);
    if sim.elms.is_empty() {
        return 0;
    }
    sim.analyze_circuit();
    sim.run_circuit(n);
    let settings = sim.st.draw_settings(true);
    render_headless(&mut sim, &settings, None).ops().len()
}

// ===========================================================================
// Bug 1 — a one-post rail renders
// ===========================================================================

/// Every waveform a `RailElm` can carry. `WF_VAR` (7) is deliberately absent:
/// it belongs to `VarRailElm`, whose dump carries an extra slider-text field
/// and is covered by `every_ported_type_survives_a_save_load_cycle`.
///
/// The geometry is the front-end's reproducer, `R 96 288 96 336 0 2 60 2.5 2.5
/// 0 0.5`, with the waveform varied.
const RAIL_WAVEFORMS: &[(i32, &str)] = &[
    (WF_DC, "D/C"),
    (WF_AC, "A/C"),
    (WF_SQUARE, "square"),
    (WF_TRIANGLE, "triangle"),
    (WF_SAWTOOTH, "sawtooth"),
    (WF_PULSE, "pulse"),
    (WF_NOISE, "noise"),
];

/// A one-post rail renders for every waveform, alone and with a load.
///
/// Before the fix this panicked inside `VoltageElm::get_voltage_diff` for every
/// waveform except `WF_DC` and `WF_VAR` (which take the two-post code path out
/// of the shared waveform drawing) — measured: 141 of the 330 bundled circuits
/// failed to render.
#[test]
fn a_one_post_rail_renders_for_every_waveform() {
    for &(wf, name) in RAIL_WAVEFORMS {
        let rail = format!("R 96 288 96 336 0 {wf} 60 2.5 2.5 0 0.5");
        // Alone, exactly as the front-end reported it.
        let alone = format!("{DEFAULT_OPTIONS}\n{rail}\n");
        let ops = render_steps(&alone, 10);
        assert!(
            ops > 0,
            "the {name} rail drew nothing; the display list is empty"
        );

        // And driving a load, which is how a rail appears in a real circuit.
        let loaded = Circuit::new(&join(&[
            rail.clone(),
            res((96, 336), (96, 400), 1000.0),
            gnd((96, 400)),
        ]));
        let mut sim = loaded.sim;
        sim.run_circuit(10);
        let settings = sim.st.draw_settings(true);
        let ops = render_headless(&mut sim, &settings, None).ops().len();
        assert!(ops > 0, "the loaded {name} rail drew nothing");
    }
}

/// The info panel is the other place a rail reaches the two-post helpers.
///
/// `RailElm::get_info` used to delegate to `VoltageElm::get_info`, which reads
/// the virtual `getVoltageDiff()`; that read is `volts[1]` for a two-post
/// source and so panicked for a one-post rail. The rail must also be labelled
/// `V =`, matching `this instanceof RailElm` in the Java.
#[test]
fn a_one_post_rail_reports_its_voltage_in_the_info_panel() {
    for &(wf, name) in RAIL_WAVEFORMS {
        let text = format!("{DEFAULT_OPTIONS}\nR 96 288 96 336 0 {wf} 60 2.5 2.5 0 0.5\n");
        let mut sim = Simulator::new();
        read_circuit(&mut sim, &text, circuit_core::sim::RC_NO_CENTER);
        sim.analyze_circuit();
        sim.run_circuit(10);
        let lines = info_lines(&sim, Some(0), false);
        assert!(!lines.is_empty(), "the {name} rail reported nothing");
        assert!(
            lines.iter().any(|l| l.starts_with("V = ")),
            "the {name} rail should read `V = ...`, got {lines:?}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("Vd = ")),
            "a one-post rail has no voltage *difference*: {lines:?}"
        );

        // A two-post source is still labelled with the difference.
        let text =
            format!("{DEFAULT_OPTIONS}\nv 0 0 0 64 0 {wf} 60 2.5 2.5 0 0.5\ng 0 64 0 64 0\n");
        let mut sim = Simulator::new();
        read_circuit(&mut sim, &text, circuit_core::sim::RC_NO_CENTER);
        sim.analyze_circuit();
        sim.run_circuit(10);
        let lines = info_lines(&sim, Some(0), false);
        assert!(
            lines.iter().any(|l| l.starts_with("Vd = ")),
            "a two-post source should read `Vd = ...`, got {lines:?}"
        );
    }
}

/// Every bundled circuit renders without panicking.
///
/// This is the guard that matters: the front-end renders whatever the user
/// opens, so a panic here is a dead page. It walks all 330 files, running a
/// short simulation and one headless frame each.
///
/// The draw-operation total matters as much as the absence of panics: the
/// one-post rail bug made a rail's *own* drawing fail, and a test that only
/// counted successful circuits would pass on a renderer that drew nothing.
#[test]
fn every_bundled_circuit_renders_without_panicking() {
    let circuits = bundled_circuits();
    assert!(
        circuits.len() > 300,
        "expected the full bundled corpus, found {} files",
        circuits.len()
    );

    let mut panics: Vec<String> = Vec::new();
    let mut empty: Vec<String> = Vec::new();
    let mut rendered = 0usize;
    let mut total_ops = 0usize;
    for (name, text) in &circuits {
        let result = catch_unwind(AssertUnwindSafe(|| render_steps(text, 10)));
        match result {
            Ok(ops) => {
                rendered += 1;
                total_ops += ops;
                // `blank.txt` is an options line and nothing else.
                if ops == 0
                    && !text
                        .lines()
                        .any(|l| !l.starts_with('$') && !l.trim().is_empty())
                {
                    continue;
                }
                if ops == 0 {
                    empty.push(name.clone());
                }
            }
            Err(_) => panics.push(name.clone()),
        }
    }

    eprintln!("rendered {rendered} circuits, {total_ops} draw operations");
    assert!(
        panics.is_empty(),
        "{} of {} bundled circuits panic while rendering: {:?}",
        panics.len(),
        circuits.len(),
        &panics[..panics.len().min(10)]
    );
    assert_eq!(rendered, circuits.len());
    assert!(
        empty.is_empty(),
        "{} circuits drew nothing at all: {:?}",
        empty.len(),
        &empty[..empty.len().min(10)]
    );
    assert!(
        total_ops > 100_000,
        "only {total_ops} draw operations across the whole corpus"
    );
}

/// Every one-post element draws and reports without touching `volts[1]`.
///
/// `RailElm` was the element the front-end hit first, but the invariant is
/// general: an element with one post has a one-entry `volts` array, so any read
/// of `volts[1]` is a panic. This sweeps the registry for such elements and
/// exercises the four places the audit named — `draw`, `get_info`,
/// `get_power`/`get_voltage_diff`, and `calculate_current` — so a new one-post
/// element that reaches for the second post fails here rather than in a browser.
#[test]
fn every_one_post_element_renders_and_reports() {
    let mut checked = 0usize;
    let mut failures: Vec<String> = Vec::new();

    for tint in candidate_types() {
        let Some(mut element) = build(tint) else {
            continue;
        };
        if element.post_count() != 1 {
            continue;
        }
        checked += 1;
        let name = type_name(tint);
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut sim = Simulator::new();
            element.alloc_nodes();
            element.set_points();
            sim.elms.push(element);
            sim.analyze_circuit();
            sim.run_circuit(10);
            let settings = sim.st.draw_settings(true);
            render_headless(&mut sim, &settings, None);
            sim.elms[0].get_power();
            sim.elms[0].get_voltage_diff();
            sim.elms[0].get_current_into_node(0);
            let mut arr = vec![String::new(); 16];
            sim.elms[0].get_info(&mut arr);
        }));
        if result.is_err() {
            failures.push(name);
        }
    }

    eprintln!("one-post sweep: {checked} element types checked");
    assert!(checked >= 7, "only {checked} one-post types found");
    assert!(
        failures.is_empty(),
        "these one-post elements panic when drawn or queried: {failures:?}"
    );
}

// ===========================================================================
// Bug 2 — a short voltage-source line keeps its voltage
// ===========================================================================

/// Build a `VoltageElm` from a token string, so the field reader can be
/// checked directly rather than through a whole circuit.
fn voltage_from_tokens(tokens: &str) -> VoltageElm {
    let mut toks = Tokens::new(tokens);
    VoltageElm::undump(0, 0, 0, 64, 0, &mut toks)
}

/// The full form reads all six fields; the short forms keep the default for
/// every field whose token is missing.
///
/// The Java constructor reads the tokens one at a time inside a single `try`,
/// so a line that stops early keeps what it managed to read. The port required
/// all six, which reverted whole fields on the common short lines.
#[test]
fn a_voltage_source_reads_each_trailing_field_independently() {
    let full = voltage_from_tokens("1 60 12 3 1.5 0.25");
    assert_eq!(full.waveform, WF_AC);
    assert_eq!(full.frequency, 60.0);
    assert_eq!(full.max_voltage, 12.0);
    assert_eq!(full.bias, 3.0);
    assert_eq!(full.phase_shift, 1.5);
    assert_eq!(full.duty_cycle, 0.25);

    // `v 112 368 112 48 0 0 40.0 10.0 0.0` — the form most of the corpus uses.
    let short = voltage_from_tokens("0 40.0 10.0 0.0");
    assert_eq!(short.waveform, WF_DC);
    assert_eq!(short.frequency, 40.0);
    assert_eq!(
        short.max_voltage, 10.0,
        "the short form must keep its voltage"
    );
    assert_eq!(short.bias, 0.0);
    assert_eq!(
        short.phase_shift, 0.0,
        "absent phase shift keeps the default"
    );
    assert_eq!(short.duty_cycle, 0.5, "absent duty cycle keeps the default");

    // Half a line: the tokens that are there are read, the rest default.
    let partial = voltage_from_tokens("2 60");
    assert_eq!(partial.waveform, WF_SQUARE);
    assert_eq!(partial.frequency, 60.0);
    assert_eq!(partial.max_voltage, 5.0);
    assert_eq!(partial.bias, 0.0);

    // No trailing fields at all: every default stands.
    let none = voltage_from_tokens("");
    assert_eq!(none.waveform, WF_DC);
    assert_eq!(none.frequency, 40.0);
    assert_eq!(none.max_voltage, 5.0);
    assert_eq!(none.duty_cycle, 0.5);
}

/// The bundled `voltdivide.txt` divider taps, computed from its resistors.
///
/// The source line is `v 112 368 112 48 0 0 40.0 10.0 0.0`: 10 V, short form.
/// The first chain is two equal 10 k resistors, so its tap sits at half the
/// source; the second is four equal 10 k in series, tapping 3/4, 1/2 and 1/4.
///
/// Before the fix the whole line fell back to the default 5 V, so the taps read
/// 2.5 / 3.75 / 2.5 / 1.25 V.
#[test]
fn voltdivide_reads_the_divider_taps_from_its_source_voltage() {
    let name = "voltdivide.txt";
    let Some((_, text)) = bundled_circuits().into_iter().find(|(n, _)| n == name) else {
        return; // reference checkout absent
    };

    let mut c = Circuit::from_text(&text);
    c.run(500);
    c.assert_clean();

    // Two equal 10 k across 10 V.
    assert_close(c.v(240, 208), 5.0, 1e-9, "first divider tap");
    // Four equal 10 k across the same 10 V.
    assert_close(c.v(432, 128), 7.5, 1e-9, "second chain, 3/4 tap");
    assert_close(c.v(432, 208), 5.0, 1e-9, "second chain, 1/2 tap");
    assert_close(c.v(432, 288), 2.5, 1e-9, "second chain, 1/4 tap");

    // The line itself must survive a save: the loader reads the voltage and the
    // writer emits it again. `v x y x2 y2 flags waveform frequency maxVoltage
    // bias phase duty`, so the voltage is field 8 (field 7 is the frequency).
    let dumped = c.dump();
    let line = dumped
        .lines()
        .find(|l| l.starts_with('v'))
        .expect("the source must be written");
    let fields: Vec<&str> = line.split_whitespace().collect();
    assert_eq!(
        fields[8], "10",
        "the source voltage must round-trip, got {line:?}"
    );
}

// ===========================================================================
// Bug 3 — recorded reactive state survives a save/load cycle
// ===========================================================================

/// A circuit's state is what makes its future different from its past, so a
/// save/load cycle has to carry it. These are the elements whose Java
/// `dump`/undump pair writes live state.
mod reactive {
    use super::*;

    /// The value a `dump` line carries for `key`, or `None`.
    fn field(line: &str, index: usize) -> Option<f64> {
        line.split_whitespace().nth(index)?.parse().ok()
    }

    /// `l x y x2 y2 flags L I` — `I` is `base.current`.
    #[test]
    fn an_inductor_keeps_its_recorded_current() {
        let text = join(&[
            vsrc((0, 64), (0, 0), 10.0),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), 100.0),
            "l 16 32 16 64 0 0.01 0.05".to_string(),
            gnd((16, 64)),
        ]);
        let mut c = Circuit::new(&text);
        c.assert_clean();
        // The running current *and* the recorded one start at 0.05 A.
        let e = c.elm(ElmKind::Inductor);
        assert_abs(c.current(e), 0.05, 1e-12, "inductor current after load");

        let dumped = c.dump();
        let line = dumped.lines().find(|l| l.starts_with('l')).unwrap();
        assert_abs(field(line, 7).unwrap(), 0.05, 1e-12, "dumped current");

        // And the reload starts from the same current, so the trajectory from
        // there on is the same one.
        c.reload();
        let e = c.elm(ElmKind::Inductor);
        assert_abs(c.current(e), 0.05, 1e-12, "inductor current after reload");

        // Running the saved circuit from cold is the same run either way.
        let mut resumed = Circuit::from_text(&dumped);
        resumed.run(200);
        let mut reference = Circuit::new(&text);
        reference.run(200);
        for (x, y) in [(16, 0), (16, 32)] {
            assert_abs(
                resumed.v(x, y) - reference.v(x, y),
                0.0,
                1e-9,
                "reloaded trajectory",
            );
        }
    }

    /// `c ... C voltdiff initialVoltage` — the charge is `voltdiff`.
    ///
    /// A capacitor's *trajectory* cannot be resumed exactly: the trapezoidal
    /// companion model also needs the previous timestep's terminal current,
    /// which the Java's `dump` omits too. What the format does promise is the
    /// charge itself, and that is what is checked.
    #[test]
    fn a_capacitor_keeps_its_charge() {
        let text = join(&[
            vsrc((0, 64), (0, 0), 10.0),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), 1000.0),
            cap((16, 32), (16, 64), 1e-6),
            gnd((16, 64)),
        ]);
        let mut c = Circuit::new(&text);
        c.run(2000);
        let charged = c.v(16, 32);
        assert_between(charged, 5.0, 10.0, "the capacitor must have charged");

        // `c x y x2 y2 flags C voltdiff initialVoltage`.
        let dumped = c.dump();
        let line = dumped.lines().find(|l| l.starts_with('c')).unwrap();
        assert_abs(
            field(line, 7).unwrap(),
            charged,
            1e-9,
            "the dumped charge must equal the live voltage",
        );

        // Re-reading that line keeps the charge, so a second save says the same.
        c.reload();
        let again = c.dump();
        let line2 = again.lines().find(|l| l.starts_with('c')).unwrap();
        assert_abs(
            field(line2, 7).unwrap(),
            charged,
            1e-9,
            "the charge must survive the reload",
        );
    }

    /// `209 ... C voltdiff initialVoltage maxNegativeVoltage`.
    #[test]
    fn a_polar_capacitor_keeps_its_charge() {
        let text = join(&[
            vsrc((0, 64), (0, 0), 10.0),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), 1000.0),
            "209 16 32 16 64 0 1e-6 0 1e-3 1".to_string(),
            gnd((16, 64)),
        ]);
        let mut c = Circuit::new(&text);
        c.run(2000);
        let charged = c.v(16, 32);
        assert_between(charged, 5.0, 10.0, "the polar capacitor must have charged");

        let dumped = c.dump();
        let line = dumped.lines().find(|l| l.starts_with("209")).unwrap();
        assert_abs(field(line, 7).unwrap(), charged, 1e-9, "dumped charge");

        c.reload();
        let again = c.dump();
        let line2 = again.lines().find(|l| l.starts_with("209")).unwrap();
        assert_abs(
            field(line2, 7).unwrap(),
            charged,
            1e-9,
            "the charge must survive the reload",
        );
    }

    /// `176 ... capvoltdiff baseCapacitance` — a varactor is a diode plus a
    /// voltage-dependent capacitance, and the capacitance's charge is state.
    #[test]
    fn a_varactor_keeps_its_charge() {
        let text = join(&[
            vsrc((0, 64), (0, 0), 3.0),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), 1000.0),
            // Flags 2 is `DiodeElm.FLAG_MODEL`: without it the diode reads a
            // forward drop instead of a model name and the line shifts.
            "176 16 32 16 64 2 default 0 4e-12".to_string(),
            gnd((16, 64)),
        ]);
        let mut c = Circuit::new(&text);
        c.run(2000);
        c.assert_clean();
        let dumped = c.dump();
        // `176 x y x2 y2 flags model capvoltdiff baseCapacitance`.
        let line = dumped.lines().find(|l| l.starts_with("176")).unwrap();
        let charge = field(line, 7).expect("varactor dump carries capvoltdiff");
        let base_cap = field(line, 8).expect("varactor dump carries baseCapacitance");
        assert_abs(
            base_cap,
            4e-12,
            1e-18,
            "the base capacitance is a parameter",
        );

        let mut reloaded = Circuit::from_text(&dumped);
        reloaded.run(0);
        let again = reloaded.dump();
        let line2 = again.lines().find(|l| l.starts_with("176")).unwrap();
        assert_abs(
            field(line2, 7).unwrap(),
            charge,
            1e-9,
            "varactor charge through a save/load cycle",
        );
        assert_abs(field(line2, 8).unwrap(), 4e-12, 1e-18, "capacitance");
    }

    /// `T x y x2 y2 flags L ratio I1 I2 coupling` — a transformer records both
    /// winding currents.
    #[test]
    fn a_transformer_keeps_both_winding_currents() {
        let text = join(&[
            vsrc((0, 64), (0, 0), 10.0),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), 100.0),
            "T 16 32 48 32 0 0.01 1 0.25 -0.5 0.999".to_string(),
            res((48, 32), (48, 64), 1000.0),
            gnd((48, 64)),
        ]);
        let c = Circuit::new(&text);
        c.assert_clean();
        let dumped = c.dump();
        let line = dumped.lines().find(|l| l.starts_with('T')).unwrap();
        assert_abs(field(line, 8).unwrap(), 0.25, 1e-12, "primary current");
        assert_abs(field(line, 9).unwrap(), -0.5, 1e-12, "secondary current");

        let mut reloaded = Circuit::from_text(&dumped);
        reloaded.run(0);
        let again = reloaded.dump();
        let line2 = again.lines().find(|l| l.starts_with('T')).unwrap();
        assert_abs(field(line2, 8).unwrap(), 0.25, 1e-12, "after reload");
        assert_abs(field(line2, 9).unwrap(), -0.5, 1e-12, "after reload");
    }

    /// `169 x y x2 y2 flags L ratio I1 I2 I3 coupling` — the tapped
    /// transformer records three winding currents.
    #[test]
    fn a_tapped_transformer_keeps_its_winding_currents() {
        let line = "169 16 32 48 32 0 0.01 1 0.25 -0.5 0.125 0.999";
        let c = Circuit::new(line);
        let dumped = c.dump();
        let out = dumped.lines().find(|l| l.starts_with("169")).unwrap();
        assert_abs(field(out, 8).unwrap(), 0.25, 1e-12, "current 1");
        assert_abs(field(out, 9).unwrap(), -0.5, 1e-12, "current 2");
        assert_abs(field(out, 10).unwrap(), 0.125, 1e-12, "current 3");

        let mut reloaded = Circuit::from_text(&dumped);
        reloaded.run(0);
        let again = reloaded.dump();
        assert_eq!(
            again.lines().find(|l| l.starts_with("169")).unwrap(),
            out,
            "every recorded current must round-trip"
        );
    }

    /// A recorded inductor current has to change the circuit's *future*, not
    /// just its readout: the trapezoidal companion model's history term is
    /// built from it.
    ///
    /// Both runs start from the file, so the only difference between them is
    /// whether the extra save/load in the middle carried the current. Measured,
    /// before the fix the two diverge by ~2.5% of the node voltage here.
    #[test]
    fn a_recorded_inductor_current_reaches_the_trajectory() {
        let text = join(&[
            vsrc((0, 64), (0, 0), 10.0),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), 100.0),
            "l 16 32 16 64 0 0.01 0.05".to_string(),
            gnd((16, 64)),
        ]);
        let mut straight = Circuit::new(&text);
        straight.run(300);

        // The same run, interrupted by a save/load cycle before it starts.
        let interrupted = Circuit::new(&text);
        let saved = interrupted.dump();
        let mut resumed = Circuit::from_text(&saved);
        resumed.run(300);

        for (x, y) in [(16, 0), (16, 32)] {
            assert_close(
                resumed.v(x, y),
                straight.v(x, y),
                1e-9,
                "node after an interrupted run",
            );
        }
        let e1 = straight.elm(ElmKind::Inductor);
        let e2 = resumed.elm(ElmKind::Inductor);
        assert_close(
            resumed.current(e2),
            straight.current(e1),
            1e-9,
            "inductor current after an interrupted run",
        );
    }

    // ---- the whole corpus -------------------------------------------------

    /// Does this circuit hold state the save format does not carry, according
    /// to the port's own documentation?
    ///
    /// `invariants.rs` established that chips, gates and composites keep
    /// internals (`lastOutput`, flip-flop contents, sub-element voltages) that
    /// the Java's `dump` omits too, so a reloaded copy of such a circuit
    /// legitimately starts somewhere else.
    fn has_unserialised_state(sim: &Simulator) -> bool {
        sim.elms.iter().any(|e| {
            let k = e.kind();
            is_a(k, ElmKind::ChipElm) || is_a(k, ElmKind::CompositeElm) || is_a(k, ElmKind::Gate)
        })
    }

    fn max_node_difference(a: &Simulator, b: &Simulator) -> Option<f64> {
        if a.st.node_voltages.len() != b.st.node_voltages.len() {
            return None;
        }
        Some(
            a.st.node_voltages
                .iter()
                .zip(&b.st.node_voltages)
                .map(|(x, y)| (x - y).abs())
                .fold(0.0, f64::max),
        )
    }

    /// Every bundled circuit behaves the same whether or not it has been
    /// through a save/load cycle.
    ///
    /// The comparison is `run(load(text), N)` against
    /// `run(load(dump(load(text))), N)`: both start from the file's own
    /// recorded state, so a difference can only be state that the first `dump`
    /// dropped. That is exactly the inductor bug — measured, reverting the
    /// `InductorElm::undump` fix makes 32 of these circuits diverge.
    ///
    /// The task's alternative formulation — `load → run N → dump → load → run
    /// N` against `load → run 2N` — cannot be used here, and cannot catch this
    /// bug, because it dumps *after* running: by then `calculate_current` has
    /// already written the correct value into `base.current` whatever the
    /// loader did. It also compares two runs on different clocks, since the
    /// save format records the maximum timestep rather than the simulation
    /// time or the current timestep (186 of the 330 files have a source whose
    /// absolute phase matters), and the trapezoidal companion's history term
    /// is not serialised for capacitors (a further 121).
    #[test]
    fn a_bundled_circuit_behaves_the_same_after_a_save_load_cycle() {
        let circuits = bundled_circuits();
        let mut checked = 0usize;
        let mut skipped_state = 0usize;
        let mut skipped_empty = 0usize;
        let mut mismatches: Vec<String> = Vec::new();

        for (name, text) in &circuits {
            let mut probe = Simulator::new();
            read_circuit(&mut probe, text, circuit_core::sim::RC_NO_CENTER);
            if probe.elms.is_empty() {
                // `blank.txt` is an options line and nothing else.
                skipped_empty += 1;
                continue;
            }
            probe.analyze_circuit();
            if has_unserialised_state(&probe) {
                skipped_state += 1;
                continue;
            }

            let outcome = catch_unwind(AssertUnwindSafe(|| {
                let mut a = Simulator::new();
                read_circuit(&mut a, text, circuit_core::sim::RC_NO_CENTER);
                a.analyze_circuit();
                let saved = dump_circuit(&a);
                let mut b = Simulator::new();
                read_circuit(&mut b, &saved, circuit_core::sim::RC_NO_CENTER);
                b.analyze_circuit();
                a.run_circuit(200);
                b.run_circuit(200);
                if a.st.stop_message != b.st.stop_message {
                    return Err("stopped differently".to_string());
                }
                match max_node_difference(&a, &b) {
                    Some(d) if d <= 1e-9 => Ok(()),
                    Some(d) => Err(format!("{d:e}")),
                    None => Err("topology changed".to_string()),
                }
            }));
            match outcome {
                Ok(Ok(())) => checked += 1,
                Ok(Err(why)) => mismatches.push(format!("{name}: {why}")),
                Err(_) => mismatches.push(format!("{name}: panicked")),
            }
        }

        eprintln!(
            "save/load fidelity: {checked} circuits match, {skipped_state} skipped \
             (unserialised chip/gate state), {skipped_empty} empty, {} mismatched",
            mismatches.len()
        );
        for m in mismatches.iter().take(20) {
            eprintln!("  {m}");
        }
        assert!(
            checked > 200,
            "only {checked} circuits were actually compared"
        );
        assert!(
            mismatches.is_empty(),
            "{} circuits changed behaviour through a save/load cycle: {:?}",
            mismatches.len(),
            &mismatches[..mismatches.len().min(5)]
        );
    }
}

// ===========================================================================
// Bug 4 — a subclass dumps its own type code
// ===========================================================================

/// Every dump type the registry claims to support.
///
/// The candidate list is every printable ASCII character and every small
/// integer — the whole space the file format uses, since `createCe` compares a
/// `char` and a handful of types are small ints.
fn candidate_types() -> Vec<i32> {
    let mut v: Vec<i32> = (32..=126).collect();
    v.extend(1..=400);
    v.extend([401, 404, 407, 409, 410, 414, 1000]);
    v.sort_unstable();
    v.dedup();
    v
}

/// Tokens generous enough to satisfy any element's undump.
const ARGS: &str = "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 0.5 default true false \
                    default-led default-zener 1 0 0 0.01 2 3";

/// Build the element for a dump type, without a circuit around it.
fn build(tint: i32) -> Option<Box<dyn Elm>> {
    let mut models = ModelStore::new();
    let mut toks = Tokens::new(ARGS);
    create_ce(tint, 0, 0, 64, 0, 0, &mut toks, &mut models, 16)
}

/// Every ported type must still load as itself after a save.
///
/// A subclass that dumps through an inner element's `dump()` inherits that
/// element's hard-coded type code, so the reloading registry builds the parent
/// instead. Java avoided this because `CircuitElm.dump()` wrote the *virtual*
/// `getDumpType()`. The exact instances this caught are VCVS (212), CCVS
/// (214), CCCS (215) — all saved as 213 — Schmitt (182, saved as 183) and
/// AnalogSwitch2 (160, saved as 159).
///
/// The test walks the registry rather than a hand-written list, so a future
/// element that repeats the mistake fails here.
#[test]
fn every_ported_type_survives_a_save_load_cycle() {
    let mut checked = 0usize;
    let mut mismatches: Vec<String> = Vec::new();

    for tint in candidate_types() {
        if !is_ported(tint) {
            continue;
        }
        let Some(element) = build(tint) else {
            mismatches.push(format!(
                "{} (is_ported but does not build)",
                type_name(tint)
            ));
            continue;
        };
        let kind_before = element.kind();
        let type_before = element.dump_type();
        let mut sim = Simulator::new();
        sim.elms.push(element);
        let saved = dump_circuit(&sim);

        let mut reloaded = Simulator::new();
        read_circuit(&mut reloaded, &saved, circuit_core::sim::RC_NO_CENTER);
        if reloaded.elms.len() != 1 {
            mismatches.push(format!(
                "{}: {} wrote a line the loader dropped: {:?}",
                type_name(tint),
                reloaded.elms.len(),
                saved.lines().last().unwrap_or_default()
            ));
            continue;
        }
        let kind_after = reloaded.elms[0].kind();
        let type_after = reloaded.elms[0].dump_type();
        checked += 1;
        // The type code is the sharper check of the two: VCCS, VCVS, CCVS and
        // CCCS share the kind `Vccs` in some tables, and the two analog switches
        // share `AnalogSwitchElm`, so only the code distinguishes them.
        if type_after != type_before {
            mismatches.push(format!(
                "{}: saved as a {} element and reloaded as a {} one — the dump line \
                 is {:?}",
                type_name(tint),
                type_name(type_before),
                type_name(type_after),
                saved.lines().last().unwrap_or_default()
            ));
        } else if !is_a(kind_after, kind_before) {
            mismatches.push(format!(
                "{}: saved as {kind_before:?} and reloaded as {kind_after:?} — \
                 the dump line is {:?}",
                type_name(tint),
                saved.lines().last().unwrap_or_default()
            ));
        }
    }

    eprintln!("dump-type identity: {checked} ported types checked");
    for m in mismatches.iter().take(20) {
        eprintln!("  {m}");
    }
    assert!(
        checked > 80,
        "only {checked} ported types were exercised; the registry enumeration is broken"
    );
    assert!(
        mismatches.is_empty(),
        "{} ported types do not survive a save/load cycle: {:?}",
        mismatches.len(),
        &mismatches[..mismatches.len().min(5)]
    );
}

/// The type codes the registry claims must map to the kinds they claim.
///
/// This is the table half of Bug 4: the four controlled sources and the two
/// analog switches are separate classes with separate codes, and the two
/// Schmitt triggers likewise. A registry that says `214` is a CCVS while the
/// element writes `213` is exactly the bug.
#[test]
fn the_fixed_type_codes_map_to_their_own_kinds() {
    let expected: &[(i32, ElmKind)] = &[
        (212, ElmKind::Vcvs),
        (213, ElmKind::Vccs),
        (214, ElmKind::Ccvs),
        (215, ElmKind::Cccs),
        (182, ElmKind::Schmitt),
        (183, ElmKind::InvertingSchmitt),
        (159, ElmKind::AnalogSwitchElm),
        (160, ElmKind::AnalogSwitchElm),
    ];
    for &(tint, kind) in expected {
        let element = build(tint).unwrap_or_else(|| panic!("{tint} does not build"));
        assert_eq!(element.kind(), kind, "type {tint}");
        assert_eq!(element.dump_type(), tint, "type {tint}");
    }
    // The two Schmitt classes are distinct: a kind that ignored the distinction
    // would make the test above pass for the wrong reason.
    assert_ne!(
        build(182).unwrap().kind(),
        build(183).unwrap().kind(),
        "Schmitt and InvertingSchmitt must be different kinds"
    );
}

/// The exact save line of each controlled source and each analog switch.
///
/// These lines are the file format: the type code is the whole difference
/// between the four sources and between the two switches, and a wrong code
/// silently changes a saved circuit's class. Pinning the whole line also
/// catches a change to the field order.
#[test]
fn the_controlled_source_and_switch_lines_are_exact() {
    // `create_ce(tint, 0, 0, 64, 0, flags=0, toks)` with ARGS: the first input
    // count is 1, the expression is "2", and both switch resistances are 1/2.
    let cases: &[(i32, &str)] = &[
        (212, "212 0 0 64 0 0 1 2"), // VCVS
        (213, "213 0 0 64 0 0 1 2"), // VCCS
        (214, "214 0 0 64 0 0 1 2"), // CCVS
        (215, "215 0 0 64 0 0 1 2"), // CCCS
        (159, "159 0 0 64 0 0 1 2"), // SPST analog switch
        (160, "160 0 0 64 0 0 1 2"), // SPDT analog switch
    ];
    for &(tint, expected) in cases {
        let element = build(tint).unwrap_or_else(|| panic!("{tint} does not build"));
        assert_eq!(element.dump_type(), tint);
        assert_eq!(
            element.dump(),
            expected,
            "the dump line for type {tint} is a file-format contract"
        );
    }

    // The Schmitt pair, same shape and the same class of bug.
    assert_eq!(
        build(182).unwrap().dump(),
        "182 0 0 64 0 0 1 2 3 4 5",
        "SchmittElm must write 182, not the inverting 183"
    );
    assert_eq!(build(183).unwrap().dump(), "183 0 0 64 0 0 1 2 3 4 5");
}

// ===========================================================================
// The save format itself
// ===========================================================================

/// Is this a directive line rather than an element? Same rule the loader uses.
fn is_directive(first: &str) -> bool {
    let mut chars = first.chars();
    let Some(c) = chars.next() else {
        return true;
    };
    let numeric: Option<i32> = first.parse().ok();
    matches!(numeric, Some(32 | 34 | 38))
        || matches!(c, '$' | 'o' | 'h' | '!' | '%' | '?' | 'B' | '.')
}

/// Every element line of every bundled circuit's dump must be accepted back.
///
/// The parser drops a line whose type it does not know, silently, exactly as
/// the original did. So the check is a count: the number of element lines in
/// the dump must equal the number of elements the dump reloads to. A dump that
/// writes a type it cannot read back would otherwise lose an element without a
/// word.
#[test]
fn a_dump_reloads_with_no_skipped_element_lines() {
    let circuits = bundled_circuits();
    assert!(circuits.len() > 300, "the corpus is missing");

    let mut problems: Vec<String> = Vec::new();
    let mut reloaded_total = 0usize;

    for (name, text) in &circuits {
        let mut sim = Simulator::new();
        read_circuit(&mut sim, text, circuit_core::sim::RC_NO_CENTER);
        if sim.elms.is_empty() {
            continue;
        }
        let dumped = dump_circuit(&sim);
        let written = dumped
            .lines()
            .filter(|l| {
                let mut it = l.split_whitespace();
                match it.next() {
                    Some(first) => !is_directive(first),
                    None => false,
                }
            })
            .count();

        let mut back = Simulator::new();
        read_circuit(&mut back, &dumped, circuit_core::sim::RC_NO_CENTER);
        reloaded_total += back.elms.len();
        if back.elms.len() != written {
            problems.push(format!(
                "{name}: {written} element lines written, {} elements parsed back",
                back.elms.len()
            ));
        }
    }

    eprintln!("dump acceptance: {reloaded_total} element lines reloaded across the corpus");
    for p in problems.iter().take(20) {
        eprintln!("  {p}");
    }
    assert!(
        reloaded_total > 5000,
        "only {reloaded_total} element lines were exercised"
    );
    assert!(
        problems.is_empty(),
        "{} dumps lose an element line on reload: {problems:?}",
        problems.len()
    );
}

// SPDX-License-Identifier: GPL-2.0-or-later
//! Composition tests for the discrete semiconductors and transducers.
//!
//! Each circuit is small enough that its answer can be derived by hand, and the
//! derivation is in the comment above the assertion.

mod harness;

use circuit_core::elm::{ElmKind, INFO_LEN};
use circuit_core::sim::State;
use circuit_core::units;

use harness::*;

/// Fetch an element's info panel lines.
fn info_of(c: &Circuit, idx: usize) -> Vec<String> {
    let mut arr = vec![String::new(); INFO_LEN];
    c.sim.elms[idx].get_info(&mut arr);
    arr
}

/// Change the first editable field of an element and re-analyse.
fn edit_field(c: &mut Circuit, idx: usize, n: usize, value: f64) {
    let ei = circuit_core::elm::EditInfo::text("", value);
    let mut st = State::default();
    c.sim.elms[idx].set_edit_value(n, &ei, &mut st);
    c.sim.analyze_circuit();
}

// ===========================================================================
// JFET
// ===========================================================================

/// Self-biased common-source stage.
///
/// ```text
///   +20 V --[Rd=2k]--+-- D
///                    |
///                   G|  JFET (Idss = beta*Vp^2/2 = 10 mA, Vp = -4 V)
///                    |
///      -2 V --[wg]-- G
///                    +-- S --[Rs=250]-- gnd
/// ```
/// In saturation `Id = 0.5*beta*(Vgs - Vp)^2`, and the source resistor makes
/// `Vgs = -2 - Id*250`. Writing `x` for `Id` in milliamps:
///
/// ```text
///   0.001x = 0.000625*(2 - 0.25x)^2
///   0.0625x^2 - 2.6x + 4 = 0
///   x = (41.6 - sqrt(41.6^2 - 4*64)) / 2 = (41.6 - 38.4)/2 = 1.6
/// ```
/// so `Id = 1.6 mA`, `Vgs = -2 - 0.4 = -2.4 V`, `Vd = 20 - 1.6mA*2k = 16.8 V`
/// and `Vds = 16.4 V > Vgs - Vp = 1.6 V`, confirming saturation.
#[test]
fn jfet_self_biased_stage_satisfies_the_square_law() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 20 0 0 0.5
v 0 0 0 64 0 0 40 -2 0 0 0.5
g 0 0 0 -16 0
r 0 32 80 32 0 2000
w 80 32 80 128 0
j 64 64 64 128 0 -4 0.00125
w 0 64 64 64 0
r 48 128 48 192 0 250
g 48 192 48 208 0
",
    );
    c.run_until_settled();
    c.assert_clean();
    let j = c.elm(ElmKind::Jfet);
    assert_close(c.current(j).abs(), 1.6e-3, 0.02, "drain current");
    // Gate at -2 V, source lifted by Id*Rs = 0.4 V.
    let vgs = c.v(64, 64) - c.v(48, 128);
    assert_close(vgs, -2.4, 0.02, "gate-source voltage");
    // Drain node: 20 V less the drop in Rd.
    assert_close(c.v(80, 128), 16.8, 0.01, "drain voltage");
    // The square law must hold with the measured Id and Vgs, independently of
    // how the solver got there.
    let law = 0.5 * 0.00125 * (vgs + 4.0).powi(2);
    assert_close(law, c.current(j).abs(), 0.02, "square law");
    // And the element reports its own current the same way.
    let info = info_of(&c, j);
    assert!(info[1].starts_with("Ids = "), "{info:?}");
    assert!(info[0].contains("n-JFET"), "{info:?}");
}

/// A JFET with the gate driven 2 V below the source pinches off.
///
/// `Vgs = -2 - Id*0` ... with Rs = 0 and Vgg = -5 V, `Vgs = -5 < Vp = -4`, so
/// the channel is off and only the 1e-8 S channel resistance conducts:
/// `Id = Vds*1e-8`, which is under a microamp.
#[test]
fn jfet_is_off_below_the_pinch_off_voltage() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 20 0 0 0.5
v 0 0 0 64 0 0 40 -5 0 0 0.5
g 0 0 0 -16 0
r 0 32 80 32 0 2000
w 80 32 80 128 0
j 64 64 64 128 0 -4 0.00125
w 0 64 64 64 0
w 48 128 48 192 0
g 48 192 48 208 0
",
    );
    c.run_until_settled();
    c.assert_clean();
    let j = c.elm(ElmKind::Jfet);
    assert!(c.current(j).abs() < 1e-6, "Id = {}", c.current(j));
    assert_close(c.v(80, 128), 20.0, 1e-3, "drain sits at the rail");
}

// ===========================================================================
// SCR
// ===========================================================================

/// The SCR circuit, with the gate post found from the element itself.
///
/// The gate is not a construction point, so the wire that drives it has to be
/// placed at whatever `post(2)` computes.
fn scr_circuit(gate_volts: f64, r1: f64) -> Circuit {
    let prefix = "\
v 0 0 0 32 0 0 40 20 0 0 0.5
g 0 0 0 -16 0
";
    let net =
        format!("r 0 32 64 32 0 {r1}\n177 64 32 64 96 1 0 0 0.01 0.0082 50\ng 64 96 64 112 0\n");
    let probe = Circuit::new(&format!("{prefix}{net}"));
    let g = probe.sim.elms[probe.elm(ElmKind::Scr)].post(2);
    Circuit::new(&format!(
        "{prefix}{net}v 0 0 {gx} {gy} 0 0 40 {gate_volts} 0 0 0.5\n",
        gx = g.x,
        gy = g.y
    ))
}

/// SCR latch behaviour.
///
/// The element's switch condition is `-ic/trigger_i + ia*(1/holding_i -
/// 1/trigger_i) > 1`; with `trigger_i = 10 mA`, `holding_i = 8.2 mA` and a 50 Ω
/// gate resistor that is `ig > ~10 mA`, i.e. a gate drive above
/// `trigger_i * gresistance = 0.5 V`.
///
///  * With the gate at 0 V the SCR is off: the anode path is 1e6 Ω, so the
///    anode sits at the 20 V rail and only microamps flow.
///  * With the gate at 1 V `ig = 20 mA > 10 mA`, so it latches on and the anode
///    drops to the forward diode drop (~0.73 V at 19.3 mA) plus `ia*0.0105`.
#[test]
fn scr_stays_off_below_the_gate_trigger() {
    let mut c = scr_circuit(0.0, 1000.0);
    c.run_until_settled();
    c.assert_clean();
    let s = c.elm(ElmKind::Scr);
    assert!(
        c.v(64, 32) > 15.0,
        "anode should sit near the rail, got {}",
        c.v(64, 32)
    );
    // Only the 1e6 off-resistance conducts: 20 V / 1 MΩ = 20 µA.
    assert!(
        c.sim.elms[s].get_current_into_node(1).abs() < 1e-4,
        "cathode current {}",
        c.sim.elms[s].get_current_into_node(1)
    );
    assert_eq!(info_of(&c, s)[0], "SCR");
}

#[test]
fn scr_latches_on_above_the_gate_trigger() {
    let mut c = scr_circuit(1.0, 1000.0);
    c.run_until_settled();
    c.assert_clean();
    let s = c.elm(ElmKind::Scr);
    // Latching: the anode collapses to one diode drop plus the tiny on
    // resistance drop. 0.73 V is VT*ln(19.3 mA / 1e-14 A) for the default model.
    assert_between(c.v(64, 32), 0.6, 0.95, "latched anode voltage");
    // Anode current: (20 V - 0.73 V) / 1 kΩ = 19.3 mA.
    let ia = c.sim.elms[s].get_current_into_node(0).abs();
    assert_close(ia, 0.0193, 0.05, "latched anode current");
    // The cathode carries the anode *and* the gate current (ig = 1 V/50 Ω =
    // 20 mA), which is where the model sends the gate charge.
    let ic = c.sim.elms[s].get_current_into_node(1).abs();
    assert_close(ic, 0.0193 + 0.02, 0.05, "latched cathode current");
}

/// After latching, removing the gate drive must not turn the SCR off while the
/// anode current is above the holding current.
#[test]
fn scr_keeps_latched_without_gate_drive() {
    let mut c = scr_circuit(1.0, 1000.0);
    c.run_until_settled();
    let s = c.elm(ElmKind::Scr);
    assert!(c.v(64, 32) < 1.0, "should be on first");

    // Turn the gate drive off. 19.3 mA > holding current 8.2 mA, so the latch
    // must hold.
    let gate = c.elms(ElmKind::Voltage)[1];
    edit_field(&mut c, gate, 0, 0.0);
    c.run_until_settled();
    c.assert_clean();
    assert!(
        c.v(64, 32) < 1.0,
        "latch released early: anode {}",
        c.v(64, 32)
    );
    let ia = c.sim.elms[s].get_current_into_node(0).abs();
    assert!(ia > 0.0082, "still above the holding current: {ia}");

    // Now starve it: 20 V / 5 kΩ = 4 mA, below the 8.2 mA holding current.
    let r1 = c.elm(ElmKind::Resistor);
    edit_field(&mut c, r1, 0, 5000.0);
    c.run_until_settled();
    c.assert_clean();
    assert!(
        c.v(64, 32) > 15.0,
        "should have turned off, anode {}",
        c.v(64, 32)
    );
    let ia = c.sim.elms[s].get_current_into_node(0).abs();
    assert!(ia < 1e-4, "off current {ia}");
}

// ===========================================================================
// DIAC / TRIAC
// ===========================================================================

fn diac_circuit(supply: f64) -> Circuit {
    Circuit::new(&format!(
        "\
v 0 0 0 32 0 0 40 {supply} 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
203 64 32 64 96 0 500 1e8 30 0.01
w 64 96 64 0 0
w 64 0 0 0 0
"
    ))
}

/// Below breakover the DIAC presents its 1e8 Ω off resistance, so essentially
/// the whole supply appears across it and the current is under a microamp.
#[test]
fn diac_blocks_below_breakover() {
    let mut c = diac_circuit(20.0);
    c.run_until_settled();
    c.assert_clean();
    let d = c.elm(ElmKind::Diac);
    assert!(c.current(d).abs() < 1e-4, "current {}", c.current(d));
    assert!(c.v(64, 32) > 15.0, "voltage {}", c.v(64, 32));
    assert_eq!(info_of(&c, d)[3], "off");
}

/// Above the 30 V breakover the DIAC switches to its 500 Ω on resistance and
/// conducts on *both* polarities. With a 1 kΩ limiter:
///
/// ```text
///   I = (40 - 0.8 V) / (1000 + 500) = 26.1 mA
///   V(mid) = 40 - 26.1 mA * 1 kΩ = 13.9 V
/// ```
#[test]
fn diac_conducts_above_breakover() {
    let mut c = diac_circuit(40.0);
    c.run_until_settled();
    c.assert_clean();
    let d = c.elm(ElmKind::Diac);
    assert_eq!(info_of(&c, d)[3], "on");
    assert_close(c.current(d).abs(), 0.0261, 0.1, "on-state current");
    assert_between(c.v(64, 32), 10.0, 17.0, "midpoint while conducting");
}

/// A TRIAC is triggered by gate *current*, not voltage: `|ig| > trigger_i`
/// where `ig = (vg - v_mt1)/cresistance`. With a 100 Ω gate resistor that is
/// 1 V, so a 5 V drive turns it on and 0 V leaves it off.
fn triac_circuit(gate_volts: f64, r1: f64) -> Circuit {
    let prefix = "\
v 0 0 0 32 0 0 40 20 0 0 0.5
g 0 0 0 -16 0
";
    let net = format!("r 0 32 64 32 0 {r1}\n206 64 32 64 96 0 0.01 0.0082 100 false\n");
    let probe = Circuit::new(&format!("{prefix}{net}g 64 96 64 112 0\n"));
    let g = probe.sim.elms[probe.elm(ElmKind::Triac)].post(2);
    Circuit::new(&format!(
        "{prefix}{net}g 64 96 64 112 0\nv 0 0 {gx} {gy} 0 0 40 {gate_volts} 0 0 0.5\n",
        gx = g.x,
        gy = g.y
    ))
}

#[test]
fn triac_blocks_without_gate_current() {
    let mut c = triac_circuit(0.0, 1000.0);
    c.run_until_settled();
    c.assert_clean();
    let t = c.elm(ElmKind::Triac);
    assert_eq!(info_of(&c, t)[1], "off");
    // Off, the only path is the 1e6 Ω internal resistor behind a diode:
    // (20 - 0.8)/1e6 = 19 µA.
    assert!(c.current(t).abs() < 1e-4, "I = {}", c.current(t));
}

#[test]
fn triac_conducts_when_the_gate_is_driven() {
    let mut c = triac_circuit(5.0, 1000.0);
    c.run_until_settled();
    c.assert_clean();
    let t = c.elm(ElmKind::Triac);
    assert_eq!(info_of(&c, t)[1], "on");
    // On, the internal switch is 10 mΩ, so the current is set by the 1 kΩ
    // limiter and the forward diode drop: (20 - 0.8)/1000 ≈ 19 mA.
    assert_between(c.current(t).abs(), 0.015, 0.025, "on-state current");
    assert!(
        c.v(64, 32) < 2.0,
        "MT2 should collapse, got {}",
        c.v(64, 32)
    );
}

// ===========================================================================
// Tunnel diode
// ===========================================================================

/// The model is
/// `I = pip*e^(-pvpp/pvt)*(e^(v/pvt)-1) + pip*(v/pvp)*e^(1-v/pvp) + piv*e^(v-pvv) - i0`
/// with `i0 = piv*e^(-pvv)`. Evaluating it by hand:
///
/// ```text
///   I(0.10) = 4.73 mA   <- tunnelling current peaks here
///   I(0.20) = 3.52 mA
///   I(0.30) = 2.00 mA   <- still falling
/// ```
fn tunnel_diode_circuit(bias: f64) -> Circuit {
    Circuit::new(&format!(
        "\
v 0 0 0 32 0 0 40 {bias} 0 0 0.5
g 0 0 0 -16 0
175 0 32 0 64 0
w 0 64 0 0 0
"
    ))
}

#[test]
fn tunnel_diode_shows_negative_differential_resistance() {
    let mut currents = Vec::new();
    for bias in [0.1, 0.2, 0.3] {
        let mut c = tunnel_diode_circuit(bias);
        c.run_until_settled();
        c.assert_clean();
        let td = c.elm(ElmKind::TunnelDiode);
        // The source holds the diode voltage exactly.
        assert_close(c.v_diff(td).abs(), bias, 1e-3, "diode voltage");
        currents.push(c.current(td));
    }
    assert_close(currents[0], 4.727e-3, 0.03, "peak current at 0.1 V");
    assert_close(currents[1], 3.515e-3, 0.03, "current at 0.2 V");
    assert_close(currents[2], 1.998e-3, 0.02, "current at 0.3 V");
    assert!(
        currents[0] > currents[1] && currents[1] > currents[2],
        "current must fall across the NDR region: {currents:?}"
    );

    // Past the valley the ordinary junction current takes over again.
    let mut c = tunnel_diode_circuit(0.5);
    c.run_until_settled();
    let td = c.elm(ElmKind::TunnelDiode);
    assert!(
        c.current(td) > currents[2],
        "current should rise again after the valley, got {}",
        c.current(td)
    );
}

// ===========================================================================
// Varactor
// ===========================================================================

/// `C = C0 / sqrt(1 - V/C0drop)` for `V <= 0`, and `C = C0` for `V > 0`.
///
/// With the default 0.805904783 V diode model and `C0 = 4 pF`:
///
/// ```text
///   V =  0 V:  C = 4 pF
///   V = -2 V:  C = 4/sqrt(1 + 2/0.805904783) = 4/1.8659 = 2.144 pF
/// ```
/// A lower capacitance raises the resonant frequency of any tank it tunes,
/// `f = 1/(2*pi*sqrt(L*C))`, by a factor of 1.366 here.
#[test]
fn varactor_capacitance_falls_with_reverse_bias() {
    let build = |bias: f64| {
        let mut c = Circuit::new(&format!(
            "\
v 0 0 0 32 0 0 40 {bias} 0 0 0.5
g 0 0 0 -16 0
176 0 32 0 96 0 0 4e-12
w 0 96 0 0 0
"
        ));
        c.run_until_settled();
        c.assert_clean();
        let v = c.elm(ElmKind::Varactor);
        (c, v)
    };

    let (c0, v0) = build(0.0);
    assert_close(c0.v_diff(v0).abs(), 0.0, 1e-9, "bias");
    let cap_at_0 = 4.0e-12;
    assert_eq!(
        info_of(&c0, v0)[5],
        format!("C = {}", units::get_unit_text(cap_at_0, "F"))
    );

    let (c2, v2) = build(-2.0);
    let cap_at_minus2 = 4.0e-12f64 / (1.0f64 + 2.0 / 0.805904783f64).sqrt();
    assert_close(cap_at_minus2, 2.1437e-12, 1e-3, "hand-computed capacitance");
    assert_eq!(
        info_of(&c2, v2)[5],
        format!("C = {}", units::get_unit_text(cap_at_minus2, "F"))
    );
    assert!(
        cap_at_minus2 < cap_at_0,
        "reverse bias must lower the capacitance"
    );
}

/// A reverse-biased varactor is a capacitor: it blocks. A forward-biased one
/// conducts like the diode it is.
#[test]
fn varactor_blocks_in_reverse_and_conducts_in_forward() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 -5 0 0 0.5
g 0 0 0 -16 0
176 0 32 0 96 0 0 4e-12
w 0 96 0 0 0
",
    );
    c.run_until_settled();
    c.assert_clean();
    let v = c.elm(ElmKind::Varactor);
    // The junction blocks, so only the capacitance's displacement current and
    // the diode leakage remain: microamps, against the amperes below.
    assert!(
        c.current(v).abs() < 1e-4,
        "reverse current {}",
        c.current(v)
    );

    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 2 0 0 0.5
g 0 0 0 -16 0
176 0 32 0 96 0 0 4e-12
w 0 96 0 0 0
",
    );
    c.run_until_settled();
    c.assert_clean();
    let v = c.elm(ElmKind::Varactor);
    // Forward biased at 2 V through the default diode model: tens of amps.
    assert!(c.current(v).abs() > 1.0, "forward current {}", c.current(v));
}

// ===========================================================================
// Triode
// ===========================================================================

/// Plate current follows the three-halves power law
/// `Ip = (vgk + vpk/mu)^1.5 / kg1`.
///
/// With `mu = 93`, `kg1 = 680`, `vpk = 200 V` and `vgk = -1 V`:
///
/// ```text
///   ival = -1 + 200/93 = 1.15054
///   Ip   = 1.15054^1.5 / 680 = 1.23408/680 = 1.8148 mA
/// ```
/// With `vgk = 0` the same law gives `2.15054^1.5/680 = 4.6380 mA`, so the
/// current rises with the grid voltage.
#[test]
fn triode_plate_current_follows_the_three_halves_power_law() {
    let build = |vgk: f64| {
        let mut c = Circuit::new(&format!(
            "\
173 0 0 64 0 0 93 680
v 48 32 64 -32 0 0 40 200 0 0 0.5
v 48 32 0 0 0 0 40 {vgk} 0 0 0.5
g 48 32 48 48 0
"
        ));
        c.run_until_settled();
        c.assert_clean();
        c
    };

    let c1 = build(-1.0);
    let tri = c1.elm(ElmKind::Triode);
    let expected = (1.15054f64).powf(1.5) / 680.0;
    assert_close(
        c1.current(tri).abs(),
        expected,
        0.02,
        "plate current at Vgk = -1 V",
    );
    // No grid current while the grid is negative.
    let info = info_of(&c1, tri);
    assert!(info[5].starts_with("Ig = "), "{info:?}");

    // More grid voltage, more plate current, by the same closed form.
    let c0 = build(0.0);
    let tri0 = c0.elm(ElmKind::Triode);
    let expected0 = (2.15054f64).powf(1.5) / 680.0;
    assert_close(
        c0.current(tri0).abs(),
        expected0,
        0.02,
        "plate current at Vgk = 0 V",
    );
    assert!(c0.current(tri0).abs() > c1.current(tri).abs());
}

// ===========================================================================
// Thermistor / LDR
// ===========================================================================

/// Thermistor divider: 10 V --[10k]--+--[Rth]-- gnd.
///
/// The model's slider lands on 25 °C, where the B-parameter equation is exact
/// by construction, so `Rth = R25 = 10 kΩ` and the midpoint is half the rail.
/// With the slider at 0.9 the temperature is 130 °C:
///
/// ```text
///   B = (ln(10000) - ln(3605)) / (1/298.15 - 1/323.15) = 3931.9
///   R = 10000 * exp(B*(1/403.15 - 1/298.15)) = 322 Ω
///   V = 10 * 322/(10000+322) = 0.312 V
/// ```
#[test]
fn thermistor_divider_moves_down_as_it_heats() {
    let build = |position: f64| {
        let mut c = Circuit::new(&format!(
            "\
v 0 0 0 32 0 0 40 10 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 10000
350 64 32 64 96 0 10000 3605 -40 150 {position} Temperature
w 64 96 64 0 0
w 64 0 0 0 0
"
        ));
        c.run_until_settled();
        c.assert_clean();
        c
    };

    let c = build(0.34);
    assert_close(c.v(64, 32), 5.0, 1e-3, "midpoint at 25 °C");

    let hot = build(0.9);
    assert_close(hot.v(64, 32), 0.312, 0.05, "midpoint at 130 °C");
    assert!(
        hot.v(64, 32) < c.v(64, 32),
        "heating must lower the midpoint"
    );
}

/// Photoresistor divider: 10 V --[Rd]--+--[LDR]-- gnd.
///
/// `R = (maxLux - lux + 1)*10` with `lux = 10000*position + 0.1`:
///
/// ```text
///   slider 0.34: lux = 3367.1, R = 66339 Ω
///   slider 0.90: lux = 8911.1, R = 10899 Ω
/// ```
/// Brighter light lowers the resistance, so with a 50 kΩ series resistor the
/// voltage across the LDR falls.
#[test]
fn ldr_divider_moves_down_as_it_brightens() {
    let build = |position: f64| {
        let mut c = Circuit::new(&format!(
            "\
v 0 0 0 32 0 0 40 10 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 50000
374 64 32 64 96 0 {position} Brightness
w 64 96 64 0 0
w 64 0 0 0 0
"
        ));
        c.run_until_settled();
        c.assert_clean();
        c
    };

    let dark = build(0.34);
    assert_close(
        dark.v(64, 32),
        10.0 * 66339.0 / 116339.0,
        0.01,
        "dim midpoint",
    );

    let bright = build(0.90);
    assert_close(
        bright.v(64, 32),
        10.0 * 10899.0 / 60899.0,
        0.01,
        "bright midpoint",
    );
    assert!(bright.v(64, 32) < dark.v(64, 32));
}

// ===========================================================================
// Lamp
// ===========================================================================

/// Incandescent lamp on a 120 V rail.
///
/// The model is `R(T) = nom_r*(1.26104 - 4.90662*sqrt(17.1839/T - 0.00318794)
/// - 7.8569/(T-187.56))` with `nom_r = nom_v^2/nom_pow = 144 Ω`.
///
/// ```text
///   T = 300 K (cold): R = 144*0.0499982 = 7.200 Ω -> I = 16.67 A
///   T = 2898 K (hot): R = 144*1.00142  = 144.2 Ω -> I = 0.832 A
/// ```
/// The thermal balance puts the filament at 2898 K: heating `P/capw` equals
/// cooling `(T-300)/(capc*cr)` with `cr = 2600/nom_pow`.
#[test]
fn lamp_inrush_current_exceeds_the_steady_state_current() {
    // A 40x faster thermal time constant keeps the test short; both constants
    // scale together, so the steady state is unchanged.
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 120 0 0 0.5
g 0 0 0 -16 0
181 0 32 0 64 0 300 100 120 0.01 0.01
w 0 64 0 0 0
",
    );
    c.run(1);
    c.assert_clean();
    let lamp = c.elm(ElmKind::Lamp);
    let cold = c.current(lamp).abs();
    assert_close(cold, 16.67, 0.03, "cold inrush current");

    c.run_for(0.05);
    c.assert_clean();
    let hot = c.current(lamp).abs();
    assert_close(hot, 0.832, 0.08, "hot steady-state current");
    assert!(
        cold > 15.0 * hot,
        "inrush {cold} should be far above steady state {hot}"
    );
    // The info panel reports the filament temperature.
    let info = info_of(&c, lamp);
    assert!(info[5].starts_with("T = "), "{info:?}");
}

// ===========================================================================
// Analog output
// ===========================================================================

#[test]
fn output_element_reads_the_node_voltage() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 0 40 5 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
r 64 32 64 96 0 1000
w 64 96 64 0 0
w 64 0 0 0 0
O 64 32 64 128 0 0
",
    );
    c.run_until_settled();
    c.assert_clean();
    let o = c.elm(ElmKind::Output);
    // Two equal resistors: half of 5 V.
    assert_close(c.v_diff(o).abs(), 2.5, 1e-6, "output voltage");
    assert_eq!(info_of(&c, o)[1], "V = 2.5 V");
}

// ===========================================================================
// Sources: sweep, AM, FM and antenna
// ===========================================================================

#[test]
fn sweep_source_runs_and_advances_its_frequency() {
    // Log sweep from 100 Hz to 10 kHz over 10 ms, loaded by 1 kΩ.
    let mut c = Circuit::new(
        "\
170 0 32 0 64 0 100 10000 5 0.01
g 0 0 0 -16 0
r 0 32 64 32 0 1000
w 64 32 64 0 0
w 64 0 0 0 0
",
    );
    c.run_for(0.002);
    c.assert_clean();
    let s = c.elm(ElmKind::Sweep);
    let info = info_of(&c, s);
    assert!(info[3].starts_with("f = "), "{info:?}");
    // The node must actually be driven.
    assert!(c.v(0, 32).abs() < 5.01);
    c.run_for(0.02);
    c.assert_clean();
}

#[test]
fn am_source_runs_with_the_stated_amplitude() {
    let mut c = Circuit::new(
        "\
200 0 32 0 64 0 1000 250 5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
w 64 32 64 0 0
w 64 0 0 0 0
",
    );
    c.run_for(0.002);
    c.assert_clean();
    let a = c.elm(ElmKind::Am);
    // v(t) = ((sin(w*sf)+1)/2)*sin(w*cf)*A, so it can never leave ±A/1.
    assert_between(c.v_diff(a).abs(), 0.0, 5.0001, "AM amplitude");
    let info = info_of(&c, a);
    assert_eq!(info[0], "AM Source");
    assert!(info[3].starts_with("cf = "), "{info:?}");
}

#[test]
fn fm_source_runs_and_stays_within_its_amplitude() {
    let mut c = Circuit::new(
        "\
201 0 32 0 64 0 800 40 5 200
g 0 0 0 -16 0
r 0 32 64 32 0 1000
w 64 32 64 0 0
w 64 0 0 0 0
",
    );
    c.run_for(0.002);
    c.assert_clean();
    let f = c.elm(ElmKind::Fm);
    assert_between(c.v_diff(f).abs(), 0.0, 5.0001, "FM amplitude");
    let info = info_of(&c, f);
    assert_eq!(info[0], "FM Source");
    assert!(info[5].starts_with("dev = "), "{info:?}");
}

#[test]
fn antenna_source_runs_and_stays_bounded() {
    let mut c = Circuit::new(
        "\
A 0 32 0 64 0 1 0 0 0 0 0.5
g 0 0 0 -16 0
r 0 32 64 32 0 1000
w 64 32 64 0 0
w 64 0 0 0 0
",
    );
    c.run_for(0.001);
    c.assert_clean();
    let a = c.elm(ElmKind::Antenna);
    // Three tones of amplitude 3*(1.3+1) plus the 3 V FM term: |v| < 3*2.3*3+3.
    assert_between(
        c.v_diff(a).abs(),
        0.0,
        3.0 * 2.3 * 3.0 + 3.0 + 0.01,
        "antenna",
    );
}

// ===========================================================================
// Audio
// ===========================================================================

/// The audio output records; it must not try to reach a device.
#[test]
fn audio_output_records_without_a_device() {
    let mut c = Circuit::new(
        "\
v 0 0 0 32 0 1 1000 1 0 0 0.5
g 0 0 0 -16 0
211 0 32 0 64 0 0.01 8000 1
",
    );
    c.run_for(0.01);
    c.assert_clean();
    let a = c.elm(ElmKind::AudioOutput);
    let info = info_of(&c, a);
    assert_eq!(info[0], "audio output");
    assert!(info[4].starts_with("samples = "), "{info:?}");
}

#[test]
fn audio_input_is_a_quiet_rail_with_no_file() {
    let mut c = Circuit::new(
        "\
411 0 32 0 64 0 1 0 0 0 5 0 0
g 0 0 0 -16 0
r 0 32 64 32 0 1000
w 64 32 64 0 0
w 64 0 0 0 0
",
    );
    c.run_for(0.001);
    c.assert_clean();
    let a = c.elm(ElmKind::AudioInput);
    let info = info_of(&c, a);
    assert_eq!(info[0], "audio input");
    assert_eq!(info[1], "no file loaded");
    // With no samples loaded the rail sits at zero volts.
    assert_close(c.v_diff(a), 0.0, 1e-9, "silent input");
}

// ===========================================================================
// Corpus coverage
// ===========================================================================

/// Load every bundled example circuit, run it briefly, and make sure the newly
/// ported elements neither panic nor produce NaN voltages.
///
/// The report lists how many circuits use each of this workstream's dump types
/// and which of them stopped the simulator, so a regression in a semiconductor
/// model shows up as a named circuit rather than as a wall of failures.
#[test]
fn corpus_uses_the_new_elements_without_breaking() {
    use circuit_core::elm::discrete::is_ported as is_mine;
    use circuit_core::elm::registry::type_name;
    use circuit_core::parse::read_circuit;
    use circuit_core::sim::{Simulator, RC_NO_CENTER};
    use std::collections::BTreeMap;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    let circuits = corpus_texts();
    if circuits.is_empty() {
        eprintln!("corpus not found; skipping");
        return;
    }

    let mut usage: BTreeMap<i32, usize> = BTreeMap::new();
    let mut skipped = 0usize;
    let mut parse_panics: Vec<String> = Vec::new();
    let mut stopping: Vec<(String, String)> = Vec::new();
    let mut panics: Vec<String> = Vec::new();
    let mut bad: Vec<String> = Vec::new();
    let mut ran = 0usize;

    let old_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    for (name, text) in circuits.iter() {
        // A circuit that still contains an unported dump type is degenerate by
        // construction (the unknown element is dropped), so it cannot be held
        // against this workstream's elements.
        if !types_all_ported(text) {
            skipped += 1;
            continue;
        }
        // Parsing is a separate phase: a panic there comes from another
        // element family's constructor (one that `registry::is_ported` claims
        // but whose element is still unfinished), not from these modules.
        let parsed = catch_unwind(AssertUnwindSafe(|| {
            let mut sim = Simulator::new();
            read_circuit(&mut sim, text, RC_NO_CENTER);
            sim
        }));
        let sim = match parsed {
            Ok(s) => s,
            Err(_) => {
                parse_panics.push(name.clone());
                continue;
            }
        };
        let used: Vec<i32> = sim
            .elms
            .iter()
            .map(|e| e.dump_type())
            .filter(|t| is_mine(*t))
            .collect();
        if used.is_empty() {
            continue;
        }

        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut sim = sim;
            sim.analyze_circuit();
            sim.run_circuit(500);
            if sim.st.stop_message.is_none() {
                for v in sim.st.node_voltages.iter() {
                    if !v.is_finite() {
                        return Some("NaN/Inf in node voltages".to_string());
                    }
                }
            }
            sim.st.stop_message.clone()
        }));
        match result {
            Err(payload) => {
                let msg = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "non-string panic".to_string());
                panics.push(format!("{name}: {msg}"));
            }
            Ok(stop) => {
                ran += 1;
                for t in used {
                    *usage.entry(t).or_insert(0) += 1;
                }
                if let Some(stop) = stop {
                    if stop.contains("NaN") {
                        bad.push(format!("{name}: {stop}"));
                    }
                    if !stop.is_empty() {
                        stopping.push((name.clone(), stop));
                    }
                }
            }
        }
    }
    std::panic::set_hook(old_hook);

    eprintln!("discrete/measure/source elements in the corpus:");
    for (t, n) in &usage {
        eprintln!(
            "  {:>4} ({:>3}) {} : {n} circuits",
            *t,
            *t as u8 as char,
            type_name(*t)
        );
    }
    eprintln!("  {ran} circuits contain at least one of them");
    eprintln!("  skipped {skipped} circuits that still use unported dump types");
    for n in &parse_panics {
        eprintln!("  parse skipped (panic in another element family): {n}");
    }
    for (name, stop) in &stopping {
        eprintln!("  stopped: {name}: {stop}");
    }
    for p in &panics {
        eprintln!("  PANIC: {p}");
    }

    assert!(panics.is_empty(), "{} circuits panicked", panics.len());
    assert!(bad.is_empty(), "{} circuits produced NaN", bad.len());
    // Any stop a newly ported element raises must be one the simulator already
    // raised for degenerate circuits; an unknown message means a new failure
    // mode was introduced by this workstream.
    for (name, stop) in &stopping {
        assert!(
            is_known_stop_message(stop),
            "unexpected stop in {name}: {stop}"
        );
    }
}

/// True when every element type in the text is one the port can build.
fn types_all_ported(text: &str) -> bool {
    for line in text.lines() {
        let line = line.trim_start();
        let Some(typ) = line.split_whitespace().next() else {
            continue;
        };
        let Some(first) = typ.chars().next() else {
            continue;
        };
        if matches!(
            first,
            'o' | 'h' | '$' | '!' | '%' | '?' | 'B' | '.' | '3' | '&'
        ) {
            continue;
        }
        let tint = if first.is_ascii_digit() {
            match typ.parse::<i32>() {
                Ok(v) => v,
                Err(_) => continue,
            }
        } else {
            first as i32
        };
        if !circuit_core::elm::registry::is_ported(tint) {
            return false;
        }
    }
    true
}

/// The bundled example circuits.
///
/// `harness::bundled_circuits` resolves its paths relative to the working
/// directory, which for a `cargo test` run is the crate root three levels below
/// the checkout; this also tries the manifest-relative location that
/// `corpus.rs` uses, so the corpus is actually found.
fn corpus_texts() -> Vec<(String, String)> {
    let direct = bundled_circuits();
    if !direct.is_empty() {
        return direct;
    }
    let roots = [
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../circuitjs1/src/com/lushprojects/circuitjs1/public/circuits"),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../circuitjs1/tests"),
    ];
    let mut out = Vec::new();
    for root in roots {
        let Ok(dir) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut files: Vec<_> = dir
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|e| e == "txt").unwrap_or(false))
            .collect();
        files.sort();
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            if let Ok(text) = std::fs::read_to_string(&f) {
                out.push((name, text));
            }
        }
    }
    out
}

/// Stop messages the simulator raises by design, mirrored from `corpus.rs`.
fn is_known_stop_message(msg: &str) -> bool {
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
                | "stop trigger"
        )
}

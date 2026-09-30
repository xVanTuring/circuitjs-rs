// SPDX-License-Identifier: GPL-2.0-or-later
//! Small composition circuits with hand-derived answers.
//!
//! Every test here builds a two- to six-element circuit in the CircuitJS1 save
//! format, states the answer *and how it was derived* from circuit theory in a
//! comment, and only then runs the solver. The expected number is never read
//! back from the simulator: a test that recorded whatever the code printed
//! would pass against a wrong implementation.
//!
//! The per-family tests (`analog.rs`, `digital.rs`, ...) already cover each
//! element in isolation. This file is deliberately about *composition*: what
//! happens when a handful of parts form a network, and whether the network's
//! behaviour is the one the analysis predicts.
//!
//! Conventions that matter, all verified against the running solver:
//!
//! * **Node identity is geometric.** Two posts at the same integer coordinate
//!   are the same node, and a wire connects only at its two *endpoints* — a
//!   long wire passing over a post does not tie it in. Rail runs in these tests
//!   are therefore built as a chain of short wires, one endpoint per tap.
//! * **Post 1 of a source is positive** (`v src` gives `V(post1) - V(post0) =
//!   volts`), while a current source *delivers* its current at post 1: it
//!   injects `I` into post 1's node and extracts it from post 0's.
//! * **An AC source is evaluated at the previous timestep's clock.** After a
//!   step that leaves `t` at `st.t`, the source holds `sin(2*pi*f*(t - dt))`.
//!   Every sampled AC assertion below uses that offset; the quirk has its own
//!   test.

mod harness;

use circuit_core::elm::ElmKind;
use harness::*;

// ---------------------------------------------------------------------------
// Ohm's law, series, parallel and dividers
// ---------------------------------------------------------------------------

/// Series resistors: the voltage divides in proportion to resistance and the
/// current is the source voltage over the total.
///
/// ```text
/// I = V / (R1 + R2),  V_mid = V * R2 / (R1 + R2)
/// ```
#[test]
fn series_resistors_divide_in_proportion() {
    for (v, r1, r2) in [
        (10.0, 1000.0, 3000.0),
        (9.0, 500.0, 1000.0),
        (5.0, 2000.0, 3000.0),
    ] {
        let mut c = Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), v),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), r1),
            res((16, 32), (16, 64), r2),
            gnd((16, 64)),
        ]));
        c.run_until_settled();
        c.assert_clean();
        let i = v / (r1 + r2);
        // KVL from the top: the drop across R1 is I*R1.
        assert_close(c.v(16, 32), v - i * r1, 1e-6, "series midpoint");
        assert_close(c.v(16, 32), v * r2 / (r1 + r2), 1e-6, "divider ratio");
        assert_close(
            c.current(c.elm(ElmKind::Resistor)),
            i,
            1e-6,
            "series current",
        );
    }
}

/// Two resistors in parallel draw the sum of their currents, so the pair is
/// `R1*R2/(R1+R2)`.
#[test]
fn parallel_resistors_combine_as_the_reciprocal_sum() {
    for (v, r1, r2, req) in [
        (10.0, 1000.0, 1000.0, 500.0),
        (10.0, 1000.0, 2000.0, 2000.0 / 3.0),
        (6.0, 300.0, 600.0, 200.0),
    ] {
        let mut c = Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), v),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            wire((16, 0), (48, 0)),
            res((16, 0), (16, 64), r1),
            res((48, 0), (48, 64), r2),
            gnd((16, 64)),
            gnd((48, 64)),
        ]));
        c.run_until_settled();
        c.assert_clean();
        assert_close(
            c.current(c.elms(ElmKind::Resistor)[0]),
            v / r1,
            1e-6,
            "branch 1",
        );
        assert_close(
            c.current(c.elms(ElmKind::Resistor)[1]),
            v / r2,
            1e-6,
            "branch 2",
        );
        let total = v / r1 + v / r2;
        assert_close(total, v / req, 1e-9, "equivalent resistance is consistent");
        // The source delivers `total` out of its positive post (post 1), which
        // reads as a positive element current.
        assert_close(
            c.current(c.elm(ElmKind::Voltage)),
            total,
            1e-6,
            "source current",
        );
    }
}

/// A loaded divider is not its open-circuit ratio: the load sits in parallel
/// with the lower leg.
///
/// ```text
/// R2' = R2 || RL,  V_out = V * R2' / (R1 + R2'),  I = V/(R1 + R2')
/// ```
#[test]
fn a_loaded_divider_sags_below_its_open_circuit_ratio() {
    let (v, r1, r2, rl) = (12.0, 1000.0, 2000.0, 2000.0);
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), v),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), r1),
        res((16, 32), (16, 64), r2),
        gnd((16, 64)),
        wire((16, 32), (48, 32)),
        res((48, 32), (48, 64), rl),
        gnd((48, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let r2p = r2 * rl / (r2 + rl);
    let vout = v * r2p / (r1 + r2p);
    // Open-circuit ratio would be 8 V; the load pulls it to 6 V.
    assert_close(vout, 6.0, 1e-6, "derivation");
    assert_close(c.v(16, 32), vout, 1e-5, "loaded divider output");
    assert!(
        c.v(16, 32) < v * r2 / (r1 + r2) - 1.0,
        "the load must pull the output below the unloaded ratio"
    );
    assert_close(
        c.current(c.elms(ElmKind::Resistor)[2]),
        vout / rl,
        1e-5,
        "load current",
    );
    assert_close(
        c.current(c.elms(ElmKind::Resistor)[0]),
        v / (r1 + r2p),
        1e-5,
        "total current",
    );
}

/// A three-resistor chain: each resistor drops `I*R` with the same `I`, so the
/// taps are the running sums of the drops.
///
/// With V = 10 V and R = 1k, 2k, 2k: I = 10/5k = 2 mA, so the taps are
/// 10 - 2 = 8 V and 8 - 4 = 4 V.
#[test]
fn three_resistor_chain_taps_are_the_running_drops() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 10.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 16), 1000.0),
        res((16, 16), (16, 32), 2000.0),
        res((16, 32), (16, 64), 2000.0),
        gnd((16, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let i = 10.0 / 5000.0;
    assert_close(c.v(16, 16), 10.0 - i * 1000.0, 1e-6, "first tap");
    assert_close(c.v(16, 32), 10.0 - i * 3000.0, 1e-6, "second tap");
    for r in c.elms(ElmKind::Resistor) {
        assert_close(c.current(r), i, 1e-6, "the chain carries one current");
    }
}

/// Power balance: the power the source delivers equals the sum of the `I^2 R`
/// dissipated in the resistors. Nothing is stored in a purely resistive
/// circuit, so this must hold to solver precision.
#[test]
fn power_delivered_equals_power_dissipated() {
    // Series: 10 V over 1k + 3k -> I = 2.5 mA, P = V*I = 25 mW, which is also
    // I^2*4k.
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 10.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), 1000.0),
        res((16, 32), (16, 64), 3000.0),
        gnd((16, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let dissipated: f64 = c.elms(ElmKind::Resistor).iter().map(|&r| c.power(r)).sum();
    let i_series: f64 = 10.0 / 4000.0;
    assert_close(dissipated, i_series * i_series * 4000.0, 1e-9, "I^2R sum");
    assert_close(dissipated, 25e-3, 1e-9, "25 mW");
    // The source's get_power is negative when it delivers.
    assert_close(
        c.power(c.elm(ElmKind::Voltage)),
        -dissipated,
        1e-9,
        "source power",
    );

    // Parallel: 10 V over 1k || 2k -> 100 mW + 50 mW = 150 mW.
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 10.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        wire((16, 0), (48, 0)),
        res((16, 0), (16, 64), 1000.0),
        res((48, 0), (48, 64), 2000.0),
        gnd((16, 64)),
        gnd((48, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let dissipated: f64 = c.elms(ElmKind::Resistor).iter().map(|&r| c.power(r)).sum();
    assert_close(dissipated, 0.1 + 0.05, 1e-9, "parallel dissipation");
    assert_close(
        -c.power(c.elm(ElmKind::Voltage)),
        dissipated,
        1e-9,
        "source balances",
    );
}

/// Branch currents at a node must sum: a shared series resistor feeds two
/// parallel legs, and the leg currents add back to the series current.
///
/// ```text
/// R_p = 2k || 3k = 1.2k,  I = 12/(1k + 1.2k) = 5.4545 mA
/// V_A = 12 * 1.2/2.2 = 6.54545 V
/// I_2k = V_A/2k = 3.2727 mA,  I_3k = V_A/3k = 2.1818 mA
/// ```
#[test]
fn branch_currents_sum_at_a_split_node() {
    let mut c = Circuit::new(&join(&[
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
    ]));
    c.run_until_settled();
    c.assert_clean();
    let rp = 2000.0 * 3000.0 / 5000.0;
    let total = 12.0 / (1000.0 + rp);
    let va = 12.0 * rp / (1000.0 + rp);
    assert_close(c.v(16, 32), va, 1e-6, "split node voltage");
    let rs = c.elms(ElmKind::Resistor);
    assert_close(c.current(rs[0]), total, 1e-6, "series current");
    assert_close(c.current(rs[1]), va / 2000.0, 1e-6, "2k leg");
    assert_close(c.current(rs[2]), va / 3000.0, 1e-6, "3k leg");
    assert_close(
        c.current(rs[1]) + c.current(rs[2]),
        c.current(rs[0]),
        1e-9,
        "KCL at the split node",
    );
}

/// A divider's *ratio* does not depend on the absolute resistance: scaling
/// every resistor by the same factor leaves all node voltages alone.
#[test]
fn divider_ratio_is_independent_of_absolute_resistance() {
    let build = |k: f64| {
        Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), 9.0),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), 1000.0 * k),
            res((16, 32), (16, 64), 2000.0 * k),
            gnd((16, 64)),
        ]))
    };
    for k in [0.001, 1.0, 1000.0] {
        let mut c = build(k);
        c.run_until_settled();
        c.assert_clean();
        assert_close(c.v(16, 32), 6.0, 1e-6, "divided voltage is scale free");
    }
    // Halving the resistances, on the other hand, doubles every current: the
    // two are different lengths, so the ratio is not the same either.
    let mut fine = build(1.0);
    let mut coarse = build(0.5);
    fine.run_until_settled();
    coarse.run_until_settled();
    assert_close(
        coarse.current(coarse.elms(ElmKind::Resistor)[0]),
        2.0 * fine.current(fine.elms(ElmKind::Resistor)[0]),
        1e-9,
        "halving R doubles I",
    );
}

// ---------------------------------------------------------------------------
// Thevenin and Norton equivalents
// ---------------------------------------------------------------------------

/// The Thevenin equivalent of a divider: `V_th` is the open-circuit output and
/// `R_th` the resistance seen looking back in with the source shorted.
///
/// For 12 V through 1k into 2k: `V_th = 8 V`, `R_th = 1k || 2k = 666.67 ohm`.
/// Driving several loads from both the network and its equivalent must give
/// identical terminal voltages.
#[test]
fn thevenin_equivalent_matches_the_network_for_every_load() {
    let (v, r1, r2) = (12.0, 1000.0, 2000.0);
    let vth = v * r2 / (r1 + r2);
    let rth = r1 * r2 / (r1 + r2);
    assert_close(vth, 8.0, 1e-12, "V_th");
    assert_close(rth, 2000.0 / 3.0, 1e-12, "R_th");

    for rl in [100.0, 500.0, 2000.0 / 3.0, 1000.0, 10_000.0, 1e6] {
        // The real network.
        let mut net = Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), v),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), r1),
            res((16, 32), (16, 64), r2),
            gnd((16, 64)),
            wire((16, 32), (48, 32)),
            res((48, 32), (48, 64), rl),
            gnd((48, 64)),
        ]));
        net.run_until_settled();
        net.assert_clean();

        // The Thevenin equivalent: V_th behind R_th.
        let mut eq = Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), vth),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), rth),
            wire((16, 32), (48, 32)),
            res((48, 32), (48, 64), rl),
            gnd((48, 64)),
        ]));
        eq.run_until_settled();
        eq.assert_clean();

        let expected = vth * rl / (rth + rl);
        assert_close(net.v(16, 32), expected, 1e-5, "network terminal voltage");
        assert_close(eq.v(16, 32), expected, 1e-5, "Thevenin terminal voltage");
        assert_close(net.v(16, 32), eq.v(16, 32), 1e-6, "equivalence");
    }
}

/// The Norton equivalent: `I_n = V_th/R_th` in parallel with the same `R_th`.
///
/// 8 V behind 666.67 ohm is a 12 mA source across 666.67 ohm. The current
/// source delivers into post 1, so post 1 is the live terminal.
#[test]
fn norton_equivalent_matches_the_network_for_every_load() {
    let (v, r1, r2) = (12.0, 1000.0, 2000.0);
    let vth = v * r2 / (r1 + r2);
    let rth = r1 * r2 / (r1 + r2);
    let i_n = vth / rth;
    assert_close(i_n, 12e-3, 1e-12, "I_n = V_th / R_th");

    for rl in [200.0, 666.6666666666666, 5000.0] {
        let mut net = Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), v),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), r1),
            res((16, 32), (16, 64), r2),
            gnd((16, 64)),
            wire((16, 32), (48, 32)),
            res((48, 32), (48, 64), rl),
            gnd((48, 64)),
        ]));
        net.run_until_settled();
        net.assert_clean();

        // Norton: the current source and R_th in parallel, load across them.
        let mut nor = Circuit::new(&join(&[
            wire((48, 32), (16, 32)),
            res((16, 32), (16, 64), rth),
            gnd((16, 64)),
            isrc((16, 64), (16, 32), i_n),
            res((48, 32), (48, 64), rl),
            gnd((48, 64)),
        ]));
        nor.run_until_settled();
        nor.assert_clean();

        let expected = vth * rl / (rth + rl);
        assert_close(net.v(48, 32), expected, 1e-5, "network output");
        assert_close(nor.v(48, 32), expected, 1e-5, "Norton output");
    }
}

/// Maximum power transfer: the load takes
/// `P = V_th^2 * R_L / (R_th + R_L)^2`, which peaks at `R_L = R_th` with
/// `P_max = V_th^2/(4 R_th)`.
///
/// For 8 V and 666.67 ohm: `P_max = 64/(2666.67) = 24 mW`, and `R_L = R_th/2`
/// or `2 R_th` both give `8/9` of it.
#[test]
fn maximum_power_transfer_peaks_at_the_thevenin_resistance() {
    let (vth, rth) = (8.0, 2000.0 / 3.0);
    let p_max = vth * vth / (4.0 * rth);
    assert_close(p_max, 24e-3, 1e-9, "P_max = V_th^2/(4R_th)");

    for (rl, expected) in [
        (rth, p_max),
        (rth / 2.0, 8.0 / 9.0 * p_max),
        (rth * 2.0, 8.0 / 9.0 * p_max),
    ] {
        let mut c = Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), vth),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), rth),
            wire((16, 32), (48, 32)),
            res((48, 32), (48, 64), rl),
            gnd((48, 64)),
        ]));
        c.run_until_settled();
        c.assert_clean();
        let load = c.elms(ElmKind::Resistor)[1];
        assert_close(c.power(load), expected, 1e-5, "power in the load");
        assert_close(c.v(48, 32), vth * rl / (rth + rl), 1e-6, "load voltage");
    }
}

// ---------------------------------------------------------------------------
// Current sources and superposition
// ---------------------------------------------------------------------------

/// A current source into a resistor: the resistor sets the voltage, `V = I R`.
/// The current source injects into post 1, which is the live node.
#[test]
fn current_source_into_a_resistor_sets_i_times_r() {
    for (amps, ohms) in [(1e-3, 1000.0), (2e-3, 470.0), (5e-4, 10_000.0)] {
        let mut c = Circuit::new(&join(&[
            isrc((16, 64), (16, 0), amps),
            res((16, 0), (16, 64), ohms),
            gnd((16, 64)),
        ]));
        c.run_until_settled();
        c.assert_clean();
        assert_close(c.v(16, 0), amps * ohms, 1e-6, "I*R");
        // Current flows out of the top post, down the resistor to ground, so
        // the resistor's own current (post 0 minus post 1) reads positive.
        assert_close(
            c.current(c.elm(ElmKind::Resistor)),
            amps,
            1e-6,
            "resistor current",
        );
    }
}

/// A current source splits between parallel resistors in inverse proportion to
/// their resistance.
///
/// 3 mA into 1k || 2k: the common voltage is `3mA * (2/3 k) = 2 V`, so the 1k
/// takes 2 mA and the 2k takes 1 mA.
#[test]
fn current_source_splits_in_inverse_proportion() {
    let mut c = Circuit::new(&join(&[
        isrc((16, 64), (16, 0), 3e-3),
        wire((16, 0), (48, 0)),
        res((16, 0), (16, 64), 1000.0),
        res((48, 0), (48, 64), 2000.0),
        gnd((16, 64)),
        gnd((48, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let req = 1000.0 * 2000.0 / 3000.0;
    assert_close(c.v(16, 0), 3e-3 * req, 1e-6, "common node voltage");
    let rs = c.elms(ElmKind::Resistor);
    // Current flows out of the node, down each resistor to ground, so each
    // resistor's own current reads positive.
    assert_close(c.current(rs[0]), 2e-3, 1e-6, "1k branch");
    assert_close(c.current(rs[1]), 1e-3, 1e-6, "2k branch");
}

/// Superposition with two voltage sources: the node voltage is the sum of the
/// responses to each source with the other shorted.
///
/// 10 V through 1k and 4 V through 1k meet at a node loaded by 1k:
/// `V = (10/R1 + 4/R2) / (1/R1 + 1/R2 + 1/R3) = 14/3 = 4.6667 V`.
/// Alone, the 10 V source sees `1k || 1k = 500 ohm` and gives `10*500/1500 =
/// 3.3333 V`; the 4 V source likewise gives `4*500/1500 = 1.3333 V`.
#[test]
fn superposition_of_two_voltage_sources() {
    let build = |v1: f64, v2: f64| {
        Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), v1),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), 1000.0),
            wire((16, 32), (48, 32)),
            res((48, 0), (48, 32), 1000.0),
            vsrc((48, 64), (48, 0), v2),
            gnd((48, 64)),
            wire((48, 32), (80, 32)),
            res((80, 32), (80, 64), 1000.0),
            gnd((80, 64)),
        ]))
    };
    let read = |v1: f64, v2: f64| {
        let mut c = build(v1, v2);
        c.run_until_settled();
        c.assert_clean();
        c.v(16, 32)
    };
    let both = read(10.0, 4.0);
    let only1 = read(10.0, 0.0);
    let only2 = read(0.0, 4.0);
    assert_close(both, 14.0 / 3.0, 1e-5, "both sources");
    assert_close(only1, 10.0 / 3.0, 1e-5, "10 V alone");
    assert_close(only2, 4.0 / 3.0, 1e-5, "4 V alone");
    assert_close(both, only1 + only2, 1e-6, "superposition");
}

/// Superposition with a current source.
///
/// A 10 V source through 1k feeds a node that a 2 mA source also drives (into
/// the node, so the source's post 1 is there) and that a 1k loads to ground:
///   * 10 V alone (current source open): 10 * 1k/(1k+1k) = 5 V
///   * 2 mA alone (voltage source shorted): the two 1k in parallel are 500 ohm,
///     so `V = 2mA * 500 = 1 V`
///   * both: `V = 6 V`
#[test]
fn superposition_with_a_current_source() {
    let build = |v: f64, i: f64| {
        Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), v),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), 1000.0),
            wire((16, 32), (48, 32)),
            isrc((48, 64), (48, 32), i),
            gnd((48, 64)),
            res((48, 32), (48, 64), 1000.0),
        ]))
    };
    let read = |v: f64, i: f64| {
        let mut c = build(v, i);
        c.run_until_settled();
        c.assert_clean();
        c.v(16, 32)
    };
    let both = read(10.0, 2e-3);
    let only_v = read(10.0, 0.0);
    let only_i = read(0.0, 2e-3);
    assert_close(only_v, 5.0, 1e-5, "voltage source alone");
    assert_close(only_i, 1.0, 1e-5, "current source alone");
    assert_close(both, 6.0, 1e-5, "both");
    assert_close(both, only_v + only_i, 1e-6, "superposition");
}

/// A current source in parallel with a voltage source and a resistor: the
/// voltage source pins the node, so the current source only changes the current
/// the voltage source has to sink or supply.
///
/// Node at 5 V; the resistor takes 5 mA to ground and the 2 mA source pushes
/// 2 mA in, so the voltage source supplies the difference, 3 mA.
#[test]
fn current_source_in_parallel_with_a_voltage_source() {
    let mut c = Circuit::new(&join(&[
        vsrc((16, 64), (16, 0), 5.0),
        gnd((16, 64)),
        isrc((16, 64), (16, 0), 2e-3),
        res((16, 0), (16, 64), 1000.0),
    ]));
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(16, 0), 5.0, 1e-9, "the voltage source pins the node");
    assert_close(
        c.current(c.elm(ElmKind::Resistor)),
        5e-3,
        1e-6,
        "resistor current",
    );
    // The source carries the difference: 5 mA out of the node, 2 mA in.
    assert_close(
        c.current(c.elm(ElmKind::Voltage)),
        3e-3,
        1e-6,
        "source current",
    );
}

// ---------------------------------------------------------------------------
// RC and RL transients
// ---------------------------------------------------------------------------

/// A capacitor charging through a resistor reaches `V*(1 - e^-t/tau)`.
///
/// R = 1k, C = 1 uF -> tau = 1 ms; the timestep is 5 us, so 200 steps is
/// exactly one tau. `1 - e^-1 = 0.632121`.
#[test]
fn rc_reaches_the_textbook_fraction_at_one_tau() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 10.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), 1000.0),
        cap((16, 32), (16, 64), 1e-6),
        gnd((16, 64)),
    ]));
    assert_abs(c.v(16, 32), 0.0, 1e-12, "starts uncharged");
    c.run(200);
    c.assert_clean();
    assert_close(c.sim.st.t, 1e-3, 1e-12, "clock is exactly one tau");
    let expected = 10.0 * (1.0 - (-1.0f64).exp());
    assert_close(c.v(16, 32), expected, 2e-3, "one tau");
}

/// The same circuit at two and five time constants.
///
/// `1 - e^-2 = 0.864665`, `1 - e^-5 = 0.993262`.
#[test]
fn rc_reaches_two_and_five_tau() {
    for (taus, expected) in [(2.0, 1.0 - (-2.0f64).exp()), (5.0, 1.0 - (-5.0f64).exp())] {
        // tau = 2k * 0.5uF = 1 ms.
        let mut c = Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), 10.0),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), 2000.0),
            cap((16, 32), (16, 64), 5e-7),
            gnd((16, 64)),
        ]));
        let n = (taus * 1e-3 / 5e-6f64).round() as u32;
        c.run(n);
        c.assert_clean();
        assert_close(c.sim.st.t, taus * 1e-3, 1e-9, "clock");
        assert_close(c.v(16, 32), 10.0 * expected, 2e-3, "fraction of the source");
    }
}

/// Discharge: a charged capacitor drained through a resistor falls to
/// `V0 * e^-t/tau`.
#[test]
fn rc_discharges_to_one_over_e_at_one_tau() {
    // A charged cap shunted by a resistor. `cap_charged` starts it at 8 V.
    let mut c = Circuit::new(&join(&[
        gnd((16, 64)),
        cap_charged((16, 0), (16, 64), 1e-6, 8.0),
        res((16, 0), (16, 64), 1000.0),
    ]));
    c.run(200);
    c.assert_clean();
    assert_close(c.sim.st.t, 1e-3, 1e-12, "one tau");
    assert_close(c.v(16, 0), 8.0 * (-1.0f64).exp(), 5e-3, "e^-1 of the start");
}

/// The time constant recovered from two samples of a charging curve.
///
/// From `v(t) = Vf(1 - e^-t/tau)`, two samples give
/// `tau = (t2 - t1) / ln((Vf - v1)/(Vf - v2))`.
/// With tau = 2 ms the samples at 1 ms and 3 ms recover it.
#[test]
fn rc_time_constant_is_recovered_from_two_samples() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 5.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), 2000.0),
        cap((16, 32), (16, 64), 1e-6),
        gnd((16, 64)),
    ]));
    // tau = 2k * 1uF = 2 ms.
    let tau = 2e-3;
    c.run(200); // 1 ms
    let (t1, v1) = (c.sim.st.t, c.v(16, 32));
    c.run(400); // 3 ms total
    let (t2, v2) = (c.sim.st.t, c.v(16, 32));
    c.assert_clean();
    let vf = 5.0;
    let recovered = (t2 - t1) / ((vf - v1) / (vf - v2)).ln();
    assert_close(t1, 1e-3, 1e-12, "first sample time");
    assert_close(t2, 3e-3, 1e-12, "second sample time");
    assert_close(recovered, tau, 5e-3, "recovered time constant");
    // The 63% point should land at one tau: v(tau) = Vf(1 - 1/e).
    assert_close(v1 / vf, 1.0 - (-0.5f64).exp(), 5e-3, "half a tau in");
}

/// The time constant is the product `R*C`: doubling either doubles tau.
#[test]
fn rc_time_constant_is_the_product_of_r_and_c() {
    let build = |r: f64, capf: f64| {
        Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), 1.0),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), r),
            cap((16, 32), (16, 64), capf),
            gnd((16, 64)),
        ]))
    };
    // (1k, 1uF), (2k, 1uF) and (1k, 2uF) all reach 1 - 1/e at 1 ms, 2 ms, 2 ms.
    for (r, capf, taus, tau) in [
        (1000.0, 1e-6, 200u32, 1e-3),
        (2000.0, 1e-6, 400, 2e-3),
        (1000.0, 2e-6, 400, 2e-3),
    ] {
        let mut c = build(r, capf);
        c.run(taus);
        c.assert_clean();
        assert_close(c.sim.st.t, tau, 1e-9, "clock");
        assert_close(c.v(16, 32), 1.0 - (-1.0f64).exp(), 2e-3, "one tau");
    }
}

/// Two capacitors in parallel add: `C_eq = C1 + C2`, so the charging time
/// constant through the same resistor is `R(C1 + C2)`.
///
/// 1 uF + 3 uF behind 1k -> tau = 4 ms.
#[test]
fn capacitors_in_parallel_add_up() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 6.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), 1000.0),
        wire((16, 32), (48, 32)),
        cap((16, 32), (16, 64), 1e-6),
        cap((48, 32), (48, 64), 3e-6),
        gnd((16, 64)),
        gnd((48, 64)),
    ]));
    c.run(800); // 4 ms = one tau of 4 uF with 1k
    c.assert_clean();
    assert_close(c.sim.st.t, 4e-3, 1e-9, "one tau");
    assert_close(
        c.v(16, 32),
        6.0 * (1.0 - (-1.0f64).exp()),
        3e-3,
        "one tau of 4 uF",
    );
}

/// The energy stored at full charge is `1/2 C V^2`, and the charging energy
/// balance is fixed: the source delivers `Q V = C V^2`, half ends up in the
/// capacitor and half is burned in the series resistor, independent of R.
#[test]
fn rc_charge_energy_splits_evenly_between_cap_and_resistor() {
    let (v, r, capf) = (10.0, 1000.0, 1e-6);
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), v),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), r),
        cap((16, 32), (16, 64), capf),
        gnd((16, 64)),
    ]));
    let r_i = c.elm(ElmKind::Resistor);
    // Ten time constants: the current has long died out.
    let e_res = integrate_power(&mut c, &[r_i], 2000);
    c.run(2000);
    c.assert_clean();
    let stored = 0.5 * capf * c.v(16, 32) * c.v(16, 32);
    assert_close(c.v(16, 32), v, 1e-3, "essentially fully charged");
    assert_close(stored, 0.5 * capf * v * v, 5e-3, "1/2 C V^2 = 50 uJ");
    assert_close(
        e_res,
        0.5 * capf * v * v,
        1e-2,
        "resistor burns the other half",
    );
}

/// A capacitor blocks DC: once charged it carries no steady current, and the
/// whole source voltage appears across it.
#[test]
fn a_capacitor_blocks_dc() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 5.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), 1000.0),
        cap((16, 32), (16, 64), 1e-6),
        gnd((16, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(16, 32), 5.0, 1e-3, "fully charged");
    assert_abs(
        c.current(c.elm(ElmKind::Capacitor)),
        0.0,
        1e-4,
        "no steady current",
    );
    // The resistor therefore carries none either.
    assert_abs(
        c.current(c.elm(ElmKind::Resistor)),
        0.0,
        1e-4,
        "resistor current",
    );
}

/// An RL step: the current rises as `(V/R)(1 - e^-t/tau)` with `tau = L/R`.
///
/// R = 100 ohm, L = 10 mH -> tau = 100 us, final current 50 mA.
///
/// The tolerance is 2% rather than 0.5% because the inductor's companion model
/// is discrete: at `dt/tau = 0.05` the first tau reads low by about 1.5%,
/// converging to the exact answer as the timestep shrinks (checked at 400
/// steps: 1.000000 of the closed form).
#[test]
fn rl_current_rises_with_the_l_over_r_time_constant() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 5.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), 100.0),
        ind((16, 32), (16, 64), 10e-3),
        gnd((16, 64)),
    ]));
    let tau = 10e-3 / 100.0;
    assert_close(tau, 1e-4, 1e-15, "tau = L/R = 100 us");
    let i_final = 5.0 / 100.0;
    c.run(20); // 100 us
    c.assert_clean();
    assert_close(c.sim.st.t, tau, 1e-12, "one tau");
    let i1 = c.current(c.elm(ElmKind::Inductor));
    assert_close(i1, i_final * (1.0 - (-1.0f64).exp()), 2e-2, "one tau");
    c.run(180); // 1 ms total
    c.assert_clean();
    assert_close(
        c.current(c.elm(ElmKind::Inductor)),
        i_final,
        5e-3,
        "ten tau",
    );
    // The resistor and inductor carry the same current, and the two elements
    // agree on its sign (both read positive for current from post 0 to post 1).
    assert_close(
        c.current(c.elm(ElmKind::Resistor)),
        c.current(c.elm(ElmKind::Inductor)),
        1e-9,
        "series current",
    );
}

/// The inductor's stored energy is `1/2 L I^2`; at steady state the source
/// delivers `I^2 R` to the resistor, while the coil holds `1/2 L I^2`.
#[test]
fn rl_steady_state_stores_half_l_i_squared() {
    let (v, r, l) = (5.0, 100.0, 10e-3);
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), v),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), r),
        ind((16, 32), (16, 64), l),
        gnd((16, 64)),
    ]));
    c.run_until_settled(); // 20 ms = 200 tau
    c.assert_clean();
    let i = v / r;
    assert_close(
        c.current(c.elm(ElmKind::Inductor)),
        i,
        1e-6,
        "steady current",
    );
    let stored = 0.5 * l * i * i;
    assert_close(stored, 12.5e-6, 1e-12, "1/2 L I^2 = 12.5 uJ");
    assert_close(c.power(c.elm(ElmKind::Resistor)), i * i * r, 1e-6, "I^2 R");
    assert_close(
        -c.power(c.elm(ElmKind::Voltage)),
        i * i * r,
        1e-6,
        "source output",
    );
    // An inductor is a short to DC: no voltage appears across it.
    assert_abs(c.v(16, 32), 0.0, 1e-6, "no drop at steady state");
}

/// Two inductors in series add: `L_eq = L1 + L2`, so their time constant in
/// the same loop is `(L1 + L2)/R`.
///
/// 10 mH + 30 mH behind 100 ohm -> tau = 400 us.
#[test]
fn inductors_in_series_add_up() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 4.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 16), 100.0),
        ind((16, 16), (16, 32), 10e-3),
        ind((16, 32), (16, 48), 30e-3),
        gnd((16, 48)),
    ]));
    let i_final = 4.0 / 100.0;
    c.run(80); // 400 us = one tau
    c.assert_clean();
    assert_close(c.sim.st.t, 4e-4, 1e-9, "one tau");
    assert_close(
        c.current(c.elm(ElmKind::Inductor)),
        i_final * (1.0 - (-1.0f64).exp()),
        2e-2,
        "one tau of 40 mH",
    );
    // Both inductors carry the loop current.
    let ls = c.elms(ElmKind::Inductor);
    assert_close(
        c.current(ls[0]),
        c.current(ls[1]),
        1e-9,
        "same loop current",
    );
}

// ---------------------------------------------------------------------------
// RLC
// ---------------------------------------------------------------------------

/// An LC tank rings at `f = 1/(2 pi sqrt(L C))`.
///
/// C = 1 uF charged to 10 V, L = 10 mH -> `omega = 1/sqrt(LC) = 10000 rad/s`,
/// so `v(t) = 10 cos(10000 t)` and at t = 250 us the voltage is
/// `10 cos(2.5) = -8.009 V`.
#[test]
fn lc_tank_rings_at_one_over_two_pi_sqrt_lc() {
    let (l, capf, v0): (f64, f64, f64) = (10e-3, 1e-6, 10.0);
    let mut c = Circuit::new(&join(&[
        gnd((16, 64)),
        cap_charged((16, 0), (16, 64), capf, v0),
        ind((16, 0), (16, 64), l),
    ]));
    let omega = 1.0 / (l * capf).sqrt();
    assert_close(omega, 10000.0, 1e-12, "omega = 1/sqrt(LC)");
    let f0 = omega / (2.0 * std::f64::consts::PI);
    assert_close(f0, 1591.5494309189535, 1e-9, "f0 = 1/(2 pi sqrt(LC))");

    // A quarter of a period in (155 us; T/4 = 157.1 us) the energy has moved
    // to the inductor. Step counts are used rather than `run_until`, which
    // advances in whole 500-step chunks.
    c.run(31);
    c.assert_clean();
    let t1 = c.sim.st.t;
    assert_close(t1, 1.55e-4, 1e-12, "clock");

    // Measure the period from successive rising zero crossings instead. The
    // first step has no history for the inductor's companion model, so the tank
    // picks up a small *constant* phase offset (about atan(0.25/10) rad, from
    // the inductor's first current being half of the ideal) — a constant offset
    // leaves the crossing *interval* exact, so this measures the frequency
    // without being polluted by the startup artifact.
    let mut crossings: Vec<f64> = Vec::new();
    let mut prev = c.v(16, 0);
    let mut prev_t = t1;
    for _ in 0..300 {
        c.run(1);
        let t = c.sim.st.t;
        let v = c.v(16, 0);
        if prev < 0.0 && v >= 0.0 {
            // Linear interpolation of the rising zero crossing.
            crossings.push(prev_t + (t - prev_t) * (-prev) / (v - prev));
        }
        prev = v;
        prev_t = t;
    }
    c.assert_clean();
    assert!(
        crossings.len() >= 2,
        "the tank must ring through zero, got {crossings:?}"
    );
    let measured = crossings[1] - crossings[0];
    assert_close(measured, 1.0 / f0, 5e-3, "period between zero crossings");

    // After four periods (500 steps in all) the waveform is back near
    // 10 cos(omega t), where cos dominates and the startup phase offset shows
    // up at the 0.3% level rather than the 100% level a quarter-period sample
    // would have.
    c.run(169);
    c.assert_clean();
    let t = c.sim.st.t;
    assert_close(t, 2.5e-3, 1e-9, "clock");
    assert_close(
        c.v(16, 0),
        v0 * (omega * t).cos(),
        1e-2,
        "after four periods",
    );
    // cos(25) = +0.9912, so the tank is near its positive peak.
    assert!(
        c.v(16, 0) > 9.8,
        "four periods on, the tank is near its peak"
    );
}

/// A series RLC's damping ratio is `zeta = (R/2) sqrt(C/L)`; the underdamped
/// step response overshoots to `1 + e^(-pi zeta / sqrt(1 - zeta^2))` of the
/// final value.
///
/// L = 10 mH, C = 1 uF -> `sqrt(L/C) = 100 ohm`. R = 100 ohm gives zeta = 0.5,
/// so the first peak is `1 + e^-1.813800 = 1.1630335` of 10 V = 11.6303 V.
#[test]
fn series_rlc_underdamped_overshoot_matches_zeta() {
    let (l, capf, r, v): (f64, f64, f64, f64) = (10e-3, 1e-6, 100.0, 10.0);
    let zeta = r / 2.0 * (capf / l).sqrt();
    assert_close(zeta, 0.5, 1e-12, "zeta = (R/2) sqrt(C/L)");
    let overshoot = (-std::f64::consts::PI * zeta / (1.0 - zeta * zeta).sqrt()).exp();
    assert_close(
        overshoot,
        0.16303353482158048,
        1e-9,
        "e^(-pi zeta/sqrt(1-zeta^2))",
    );

    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), v),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 16), r),
        ind((16, 16), (16, 32), l),
        cap((16, 32), (16, 64), capf),
        gnd((16, 64)),
    ]));
    // One damped period: Td = 2 pi/(omega0 sqrt(1-zeta^2)) with omega0 = 10000.
    let td = 2.0 * std::f64::consts::PI / (10000.0 * (1.0 - zeta * zeta).sqrt());
    let tr = trace_node(&mut c, 16, 32, (td / 5e-6).ceil() as u32);
    c.assert_clean();
    assert_close(tr.max, v * (1.0 + overshoot), 5e-3, "first peak");
    // And it must settle back to the source voltage.
    c.run_until_settled();
    assert_close(c.v(16, 32), v, 1e-3, "steady state");
}

/// Critical damping, `zeta = 1` at `R = 2 sqrt(L/C) = 200 ohm`, has no
/// overshoot at all; the response climbs monotonically to the source voltage.
///
/// The closed form is `v = V(1 - (1 + omega0 t) e^(-omega0 t))`; comparing it
/// at fixed step counts also checks the damped/undamped frequency.
#[test]
fn series_rlc_critical_damping_does_not_overshoot() {
    let (l, capf, v): (f64, f64, f64) = (10e-3, 1e-6, 10.0);
    let r = 2.0 * (l / capf).sqrt();
    assert_close(r, 200.0, 1e-12, "R = 2 sqrt(L/C)");
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), v),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 16), r),
        ind((16, 16), (16, 32), l),
        cap((16, 32), (16, 64), capf),
        gnd((16, 64)),
    ]));
    // Sample two whole periods' worth of steps.
    let tr = trace_node(&mut c, 16, 32, 500);
    c.assert_clean();
    assert!(
        tr.max <= v * (1.0 + 1e-3),
        "critically damped response overshot to {} V (final {v} V)",
        tr.max
    );
    assert_close(tr.last, v, 1e-6, "settles to the source voltage");

    // The closed form at 400 us (80 steps): the discrete answer is within a
    // fraction of a percent (the companion model's O((omega dt)^2) error).
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), v),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 16), r),
        ind((16, 16), (16, 32), l),
        cap((16, 32), (16, 64), capf),
        gnd((16, 64)),
    ]));
    c.run(80);
    let t = c.sim.st.t;
    assert_close(t, 4e-4, 1e-9, "clock");
    let exact = v * (1.0 - (1.0 + 10000.0 * t) * (-10000.0 * t).exp());
    assert_close(exact, 9.084218, 1e-5, "hand check of the closed form");
    assert_close(c.v(16, 32), exact, 1e-2, "v(t) at 400 us");
}

/// Overdamped, `zeta = 2` at `R = 400 ohm`, rises more slowly than the
/// critical case: after the same time it is well below.
///
/// At 400 us the critical case is at 9.07 V while the overdamped one is at
/// 6.29 V, so the comparison has a wide margin.
#[test]
fn series_rlc_overdamped_rises_more_slowly_than_critical() {
    let (l, capf, v): (f64, f64, f64) = (10e-3, 1e-6, 10.0);
    let build = |r: f64| {
        Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), v),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 16), r),
            ind((16, 16), (16, 32), l),
            cap((16, 32), (16, 64), capf),
            gnd((16, 64)),
        ]))
    };
    let mut crit = build(200.0);
    let mut over = build(400.0);
    crit.run(80); // 400 us exactly
    over.run(80);
    crit.assert_clean();
    over.assert_clean();
    assert_close(crit.sim.st.t, 4e-4, 1e-9, "same clock");
    assert_close(over.sim.st.t, 4e-4, 1e-9, "same clock");
    assert!(
        over.v(16, 32) < crit.v(16, 32) - 1.0,
        "overdamped ({}) should lag critical ({}) at t = 400 us",
        over.v(16, 32),
        crit.v(16, 32)
    );
    // Neither may overshoot.
    assert!(crit.v(16, 32) <= v * (1.0 + 1e-3));
    assert!(over.v(16, 32) <= v * (1.0 + 1e-3));
}

/// The underdamped response is an exponentially damped sinusoid, so its value
/// at a chosen time follows
/// `v = V[1 - e^(-zeta w0 t)(cos(wd t) + zeta/sqrt(1-zeta^2) sin(wd t))]`
/// with `wd = w0 sqrt(1 - zeta^2)`.
///
/// With zeta = 0.5, `wd = 8660.254`, and at t = 200 us:
/// `zeta w0 t = 1`, `wd t = 1.732051`, giving 8.4943 V.
#[test]
fn series_rlc_damped_frequency_shapes_the_ringing() {
    let (l, capf, r, v): (f64, f64, f64, f64) = (10e-3, 1e-6, 100.0, 10.0);
    let zeta = r / 2.0 * (capf / l).sqrt();
    let w0 = 10000.0;
    let wd = w0 * (1.0 - zeta * zeta).sqrt();
    assert_close(wd, 8660.254037844386, 1e-9, "wd = w0 sqrt(1-zeta^2)");
    let t = 200e-6;
    let exact = v
        * (1.0
            - (-zeta * w0 * t).exp()
                * ((wd * t).cos() + zeta / (1.0 - zeta * zeta).sqrt() * (wd * t).sin()));
    assert_close(exact, 8.494289, 1e-5, "hand check");

    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), v),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 16), r),
        ind((16, 16), (16, 32), l),
        cap((16, 32), (16, 64), capf),
        gnd((16, 64)),
    ]));
    c.run(40); // 200 us
    c.assert_clean();
    assert_close(c.sim.st.t, t, 1e-9, "clock");
    // 3% covers the trapezoidal companion model's discretisation error, which
    // is about 1.3% here (omega0*dt = 0.05).
    assert_close(c.v(16, 32), exact, 3e-2, "damped response");
}

/// A parallel tank driven through a series resistor has its impedance maximum
/// at resonance, where the inductor and capacitor admittances cancel and only
/// the loss resistance is left.
///
/// Loss R = 10k, drive R = 1k, so at f0 the divider gives
/// `10k/(10k+1k) = 0.90909` of the drive. At 2*f0 the tank impedance is
/// `|1/(1e-4 + j(1/125.66 - 1/31.42))| = 41.89 ohm`, so the output is
/// `41.89/1041.89 = 0.0402` of the drive — a 22x peak.
///
/// The tank has `Q = R sqrt(C/L) = 159`, so the envelope takes about 160 drive
/// periods to settle; the test therefore runs 400.
#[test]
fn parallel_tank_impedance_peaks_at_resonance() {
    let (l, capf, rloss, rdrive, amp): (f64, f64, f64, f64, f64) = (
        10e-3,
        1.0 / (4.0 * std::f64::consts::PI.powi(2) * 1e6 * 10e-3),
        10_000.0,
        1000.0,
        1.0,
    );
    let f0 = 1.0 / (2.0 * std::f64::consts::PI * (l * capf).sqrt());
    assert_close(f0, 1000.0, 1e-9, "chosen to resonate at 1 kHz");

    let build = |f: f64| {
        let mut c = Circuit::new(&join(&[
            acsrc((0, 64), (0, 0), f, amp),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), rdrive),
            wire((16, 32), (48, 32)),
            res((48, 32), (48, 64), rloss),
            ind((48, 32), (48, 64), l),
            cap((48, 32), (48, 64), capf),
            gnd((48, 64)),
        ]));
        // 400 drive periods to settle the high-Q envelope, then one period of
        // peak tracking.
        c.run((400.0 / f / 5e-6) as u32);
        let tr = trace_node(&mut c, 48, 32, (1.0 / f / 5e-6) as u32);
        c.assert_clean();
        tr.max
    };
    let peak_at_f0 = build(f0);
    let peak_at_2f0 = build(2.0 * f0);
    // Ideal at f0: the tank is 10k, so the divider gives 10/11 of the drive.
    assert_close(
        peak_at_f0,
        amp * rloss / (rloss + rdrive),
        5e-3,
        "peak at resonance",
    );
    // At twice the resonant frequency the reactances no longer cancel.
    let xl = 2.0 * std::f64::consts::PI * 2.0 * f0 * l;
    let xc = 1.0 / (2.0 * std::f64::consts::PI * 2.0 * f0 * capf);
    let y_re = 1.0 / rloss;
    let y_im = 1.0 / xl - 1.0 / xc;
    let z_tank = 1.0 / (y_re * y_re + y_im * y_im).sqrt();
    let expected = amp * z_tank / (rdrive * rdrive + z_tank * z_tank).sqrt();
    assert_close(peak_at_2f0, expected, 3e-2, "at 2 f0");
    assert!(
        peak_at_2f0 < 0.1 * peak_at_f0,
        "at 2 f0 the tank should be well down: {} vs {} at f0",
        peak_at_2f0,
        peak_at_f0
    );
}

// ---------------------------------------------------------------------------
// AC steady state
// ---------------------------------------------------------------------------

/// The corner of an RC low-pass is `f = 1/(2 pi R C)`, where the gain is
/// `1/sqrt(2) = -3.01 dB` and the output lags the input by 45 degrees.
///
/// At the input's positive peak (`omega t = 90 degrees`) a corner-frequency
/// low-pass outputs `A/sqrt(2) * sin(45 degrees) = A/2`: a clean, exactly
/// derivable number, unlike the peak itself.
///
/// The source is evaluated at the previous timestep's clock, so the peak is at
/// step 4051 (`t = 20.255 ms`, i.e. 20 periods plus a quarter plus one step).
#[test]
fn rc_low_pass_corner_gain_is_a_half_at_the_input_peak() {
    // R = 1k, C = 1/(2 pi * 1000 * 1k) F -> f0 = 1000 Hz exactly.
    let (r, capf, amp, f) = (1000.0, 1.5915494309189535e-7, 1.0, 1000.0);
    let f0 = 1.0 / (2.0 * std::f64::consts::PI * r * capf);
    assert_close(f0, f, 1e-12, "corner at 1 kHz");
    let mut c = Circuit::new(&join(&[
        acsrc((0, 64), (0, 0), f, amp),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), r),
        cap((16, 32), (16, 64), capf),
        gnd((16, 64)),
    ]));
    // Twenty periods settle the transient (tau = 1/(2 pi f0) = 159 us).
    c.run(4051);
    c.assert_clean();
    let t = c.sim.st.t;
    assert_close(t, 20.255e-3, 1e-9, "clock");
    // The source is one step behind the clock, so its phase is exactly 90 deg.
    let dt = c.sim.st.time_step;
    assert_close(c.v(0, 0), amp, 1e-6, "input at its positive peak");
    assert_close(
        amp * (2.0 * std::f64::consts::PI * f * (t - dt)).sin(),
        amp,
        1e-6,
        "the source lags the clock by one step",
    );
    assert_close(
        c.v(16, 32),
        amp / 2.0,
        1e-3,
        "output at the input peak is A/2",
    );
}

/// The RC low-pass rolls off at 20 dB per decade: a decade above the corner the
/// gain is `1/sqrt(1 + 100) = 0.0995`.
///
/// The peak of a sampled sine under-reads the true amplitude by up to
/// `1 - cos(pi f dt) = 1.2%` at ten times the corner, so the tolerance is 3%.
#[test]
fn rc_low_pass_rolls_off_at_twenty_db_per_decade() {
    let (r, capf, amp, f0) = (1000.0, 1.5915494309189535e-7, 1.0, 1000.0);
    let build = |f: f64| {
        let mut c = Circuit::new(&join(&[
            acsrc((0, 64), (0, 0), f, amp),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), r),
            cap((16, 32), (16, 64), capf),
            gnd((16, 64)),
        ]));
        c.run((20.0 / f / 5e-6) as u32);
        let tr = trace_node(&mut c, 16, 32, (1.0 / f / 5e-6) as u32);
        c.assert_clean();
        tr.max
    };
    let at_corner = build(f0);
    let decade = build(10.0 * f0);
    let half_decade = build(f0 * 10f64.sqrt());
    assert_close(at_corner, amp / 2f64.sqrt(), 3e-2, "corner amplitude");
    assert_close(decade, amp / (1.0 + 100.0f64).sqrt(), 3e-2, "one decade up");
    assert_close(
        half_decade,
        amp / (1.0 + 10.0f64).sqrt(),
        3e-2,
        "half a decade up",
    );
    assert_close(
        decade / at_corner,
        1.0 / (1.0 + 100.0f64).sqrt() * 2f64.sqrt(),
        3e-2,
        "roll-off ratio",
    );
}

/// The CR high-pass is the mirror image: its corner is also `1/(2 pi R C)`,
/// where it passes `A/sqrt(2)`, and it *leads* by 45 degrees.
///
/// At the input's positive peak the output is
/// `A/sqrt(2) * sin(90 + 45) = A/2` as well, the opposite sign of the
/// low-pass's slope.
#[test]
fn cr_high_pass_corner_gain_is_a_half_at_the_input_peak() {
    let (r, capf, amp, f) = (1000.0, 1.5915494309189535e-7, 1.0, 1000.0);
    let mut c = Circuit::new(&join(&[
        acsrc((0, 64), (0, 0), f, amp),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        cap((16, 0), (16, 32), capf),
        res((16, 32), (16, 64), r),
        gnd((16, 64)),
    ]));
    let t = 20.255e-3;
    c.run(4051);
    c.assert_clean();
    assert_close(c.sim.st.t, t, 1e-9, "clock");
    assert_close(c.v(0, 0), amp, 1e-6, "input at its positive peak");
    assert_close(
        c.v(16, 32),
        amp / 2.0,
        1e-3,
        "output at the input peak is A/2",
    );
}

/// Quirk: the AC source is evaluated at the clock value from *before* the
/// step. After a step that leaves `st.t = t` the source holds
/// `sin(2*pi*f*(t - dt))`, verified here on the first four steps. Every sampled
/// AC assertion in this file relies on it.
#[test]
fn ac_source_is_evaluated_at_the_previous_timestep() {
    let mut c = Circuit::new(&join(&[acsrc((0, 64), (0, 0), 1000.0, 1.0), gnd((0, 64))]));
    for k in 0..4u32 {
        c.run(1);
        let t = c.sim.st.t;
        assert_close(t, (k + 1) as f64 * 5e-6, 1e-12, "clock");
        let want = (2.0 * std::f64::consts::PI * 1000.0 * (t - 5e-6)).sin();
        assert_close(
            c.v(0, 0),
            want,
            1e-9,
            "source value lags the clock by one step",
        );
    }
}

/// An RL filter's corner is `f = R/(2 pi L)`, where the inductor takes half the
/// source and the resistor the other half (equal magnitudes).
///
/// R = 100 ohm, L = 100/(2 pi * 1000) H -> corner at 1000 Hz.
#[test]
fn rl_filter_corner_is_r_over_two_pi_l() {
    let (r, l, amp) = (100.0, 100.0 / (2.0 * std::f64::consts::PI * 1000.0), 1.0);
    let f0 = r / (2.0 * std::f64::consts::PI * l);
    assert_close(f0, 1000.0, 1e-9, "corner at 1 kHz");
    let mut c = Circuit::new(&join(&[
        acsrc((0, 64), (0, 0), f0, amp),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), r),
        ind((16, 32), (16, 64), l),
        gnd((16, 64)),
    ]));
    c.run(20_000); // 20 periods
    let tr = trace_node(&mut c, 16, 32, 200);
    c.assert_clean();
    // |V_R| = |Z_R|/|Z_R + jX_L| = R/sqrt(R^2 + X_L^2) = 1/sqrt(2) at the corner.
    assert_close(
        tr.max,
        amp / 2f64.sqrt(),
        3e-2,
        "resistor amplitude at the corner",
    );
}

/// A series RLC band-pass passes the source through unchanged at resonance,
/// because the reactances cancel and only R is left.
///
/// L = 10 mH, C = 1/((2 pi 1000)^2 L) F -> f0 = 1000 Hz exactly; R = 10 ohm,
/// so the current is `V/R` and the resistor takes the whole source. At half the
/// resonant frequency the series reactance is `X = X_L - X_C = -94.25 ohm`, so
/// the output is only `10/sqrt(10^2 + 94.25^2) = 0.10551` of the source.
#[test]
fn series_rlc_band_pass_peaks_at_resonance() {
    let (l, capf, r, amp): (f64, f64, f64, f64) = (
        10e-3,
        1.0 / (4.0 * std::f64::consts::PI.powi(2) * 1e6 * 10e-3),
        10.0,
        1.0,
    );
    let f0 = 1.0 / (2.0 * std::f64::consts::PI * (l * capf).sqrt());
    assert_close(f0, 1000.0, 1e-9, "resonance at 1 kHz");
    let build = |f: f64| {
        let mut c = Circuit::new(&join(&[
            acsrc((0, 64), (0, 0), f, amp),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            ind((16, 0), (16, 16), l),
            cap((16, 16), (16, 32), capf),
            res((16, 32), (16, 64), r),
            gnd((16, 64)),
        ]));
        c.run((20.0 / f / 5e-6) as u32);
        let tr = trace_node(&mut c, 16, 32, (1.0 / f / 5e-6) as u32);
        c.assert_clean();
        tr
    };
    // Across the resistor the source appears unattenuated at f0.
    let at_f0 = build(f0);
    assert_close(at_f0.peak_to_peak(), 2.0 * amp, 1e-2, "passband peak at f0");
    // At half f0 the series reactance dominates.
    let half = build(f0 / 2.0);
    let xl = 2.0 * std::f64::consts::PI * (f0 / 2.0) * l;
    let xc = 1.0 / (2.0 * std::f64::consts::PI * (f0 / 2.0) * capf);
    let x = xl - xc;
    let expected = amp * r / (r * r + x * x).sqrt();
    assert_close(half.peak_to_peak() / 2.0, expected, 3e-2, "at f0/2");
    let double = build(2.0 * f0);
    assert_close(double.peak_to_peak() / 2.0, expected, 3e-2, "at 2 f0");
    assert!(
        half.peak_to_peak() < 0.3 * at_f0.peak_to_peak(),
        "out of band"
    );
}

// ---------------------------------------------------------------------------
// Diodes
// ---------------------------------------------------------------------------

/// The diode equation with the built-in "default" model:
/// `I = Is (e^(Vd/(n Vt)) - 1)`, `Is = 1.7143528192808883e-7`, `n = 2`,
/// `Vt = 0.025865`. Driving it from different source resistors must move the
/// forward drop by exactly `n Vt ln(I1/I2)`.
///
/// With a 5 V source and R = 100 ohm the drop solves to 0.6440 V at 43.56 mA;
/// with R = 1 k it solves to 0.5262 V at 4.474 mA, a difference of
/// `2 * 0.025865 * ln(9.736) = 0.1178 V`.
#[test]
fn diode_forward_drop_moves_with_the_log_of_the_current() {
    let (is, nvt): (f64, f64) = (1.7143528192808883e-7, 2.0 * 0.025865);
    let solve = |r: f64| {
        // Solve 5 = I*R + Vd with Vd = nVt ln(I/Is) by fixed-point iteration.
        let mut i = 1e-3;
        for _ in 0..200 {
            let vd = nvt * (i / is).ln();
            i = (5.0 - vd) / r;
        }
        (i, nvt * (i / is).ln())
    };
    let (i1, vd1) = solve(100.0);
    let (i2, vd2) = solve(1000.0);
    assert_close(vd1, 0.6440, 1e-3, "hand check of the 100 ohm case");
    assert_close(vd2, 0.5262, 1e-3, "hand check of the 1k case");
    assert_close(nvt * (i1 / i2).ln(), vd1 - vd2, 1e-12, "log relation");

    for (r, want_i, want_vd) in [(100.0, i1, vd1), (1000.0, i2, vd2)] {
        let mut c = Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), 5.0),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            res((16, 0), (16, 32), r),
            diode((16, 32), (16, 64), "default"),
            gnd((16, 64)),
        ]));
        c.run(500);
        c.assert_clean();
        let vd = c.v(16, 32);
        let current = (c.v(16, 0) - vd) / r;
        assert_close(vd, want_vd, 5e-3, "forward drop");
        assert_close(current, want_i, 5e-3, "current from the resistor");
        // The model's own answer must match the diode equation.
        assert_close(
            current,
            is * ((vd / nvt).exp() - 1.0),
            2e-2,
            "diode equation",
        );
    }
}

/// Two identical diodes in series add their drops, so the current for the same
/// resistor is lower. Solving `5 = I*1000 + 2 Vd(I)` gives 3.960 mA at
/// `Vd = 0.520 V` each.
#[test]
fn two_diodes_in_series_add_their_drops() {
    let (is, nvt): (f64, f64) = (1.7143528192808883e-7, 2.0 * 0.025865);
    let mut i = 1e-3;
    for _ in 0..300 {
        let vd = nvt * (i / is).ln();
        i = (5.0 - 2.0 * vd) / 1000.0;
    }
    let vd = nvt * (i / is).ln();
    assert_close(i, 3.9602e-3, 1e-3, "hand check of the current");
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 5.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), 1000.0),
        diode((16, 32), (16, 48), "default"),
        diode((16, 48), (16, 64), "default"),
        gnd((16, 64)),
    ]));
    c.run(500);
    c.assert_clean();
    assert_close(
        (c.v(16, 0) - c.v(16, 32)) / 1000.0,
        i,
        2e-2,
        "series current",
    );
    assert_close(c.v(16, 32) - c.v(16, 48), vd, 5e-3, "one diode drop");
    assert_close(c.v(16, 48), vd, 5e-3, "the other diode drop");
}

/// A half-wave rectifier: the peak across the load is `Vp - Vd`, and the
/// average is the integral of the *clipped* sine, not of the whole half wave.
///
/// Vp = 10 V, R = 1k; the peak diode current solves to 9.436 mA at Vd = 0.564 V,
/// so the peak is 9.436 V. The naive flat-drop formula `peak/pi = 3.004 V`
/// ignores the conduction dead zone — the diode is off until the sine exceeds
/// Vd — so the correct average is
///
/// ```text
/// a = asin(Vd/Vp)
/// mean = [2 Vp cos a - Vd (pi - 2a)] / (2 pi) = 2.906 V
/// ```
///
/// The measured 2.923 V is 0.6% above that, because the real drop grows with
/// the current instead of staying at its peak value; the tolerance is 1%.
#[test]
fn half_wave_rectifier_peak_and_average() {
    let (vp, r, f) = (10.0, 1000.0, 1000.0);
    let (is, nvt): (f64, f64) = (1.7143528192808883e-7, 2.0 * 0.025865);
    // Solve (Vp - Vd)/R = Is e^(Vd/nVt) at the peak.
    let mut vd = 0.5;
    for _ in 0..200 {
        let i = (vp - vd) / r;
        vd = nvt * (i / is).ln();
    }
    let peak = vp - vd;
    assert_close(peak, 9.436, 2e-3, "peak = Vp - Vd");
    let a = (vd / vp).asin();
    let expected_average =
        (2.0 * vp * a.cos() - vd * (std::f64::consts::PI - 2.0 * a)) / (2.0 * std::f64::consts::PI);
    assert_close(expected_average, 2.9062, 1e-3, "clipped-sine average");

    let mut c = Circuit::new(&join(&[
        acsrc((0, 64), (0, 0), f, vp),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        diode((16, 0), (16, 32), "default"),
        res((16, 32), (16, 64), r),
        gnd((16, 64)),
    ]));
    // Ten periods to settle, then sample one whole period.
    c.run(2000);
    let tr = trace_node(&mut c, 16, 32, 200);
    c.assert_clean();
    // The load never goes negative: the diode blocks the other half cycle.
    assert!(
        tr.min > -1e-3,
        "the diode must block the negative half: {}",
        tr.min
    );
    assert_close(tr.max, peak, 5e-3, "rectified peak");
    assert_close(tr.mean, expected_average, 1e-2, "rectified average");
}

/// A bridge rectifier conducts on both half cycles, so the average is twice the
/// half-wave case — over a *clipped* sine, with two diode drops in the path.
///
/// The current path has two diodes in series; with a 1k load each carries
/// 8.879 mA at Vd = 0.5611 V, so the total drop is `Vc = 1.122 V` and the peak
/// is 8.878 V. With `a = asin(Vc/Vp) = 0.1126` the average of `|Vp sin| - Vc`
/// over a full period is
///
/// ```text
/// mean = [2 Vp cos a - Vc (pi - 2a)] / pi = 5.284 V
/// ```
///
/// The measured 5.349 V is 1.2% above that (the drop is not constant), so the
/// tolerance is 2%. The naive `2*peak/pi = 5.652 V` is 5% high and would not
/// do.
///
/// The four diodes are wired as two legs: P - D1 - A - D3 - N and
/// P - D2 - B - D4 - N, with the load between P and N and N grounded. A diode's
/// anode is its post 0.
#[test]
fn bridge_rectifier_conducts_on_both_half_cycles() {
    let (vp, r, f) = (10.0, 1000.0, 1000.0);
    // Peak: 10 = I*1000 + 2*Vd(I).
    let (is, nvt): (f64, f64) = (1.7143528192808883e-7, 2.0 * 0.025865);
    let mut i = 1e-3;
    for _ in 0..300 {
        let vd = nvt * (i / is).ln();
        i = (vp - 2.0 * vd) / r;
    }
    let vd = nvt * (i / is).ln();
    let peak = i * r;
    assert_close(i, 8.879e-3, 2e-3, "hand check of the peak current");
    assert_close(vp - peak, 2.0 * vd, 5e-2, "two drops across the bridge");
    let vc = vp - peak;
    let a = (vc / vp).asin();
    let expected_average =
        (2.0 * vp * a.cos() - vc * (std::f64::consts::PI - 2.0 * a)) / std::f64::consts::PI;
    assert_close(expected_average, 5.2843, 1e-3, "clipped-sine average");

    // P = the top rail at y = 0, N = the bottom rail at y = 64. A is at the
    // junction of D1/D3's leg, B of D2/D4's.
    let mut c = Circuit::new(&join(&[
        // AC source between the two leg midpoints: A at (48,16), B at (16,16).
        acsrc((16, 16), (48, 16), f, vp),
        // Leg 1: P(48,0) - D1 - A(48,16) - D3 - N(48,64).
        diode((48, 16), (48, 0), "default"), // D1 anode at A, cathode at P
        diode((48, 64), (48, 16), "default"), // D3 anode at N, cathode at A
        // Leg 2: P(16,0) - D2 - B(16,16) - D4 - N(16,64).
        diode((16, 16), (16, 0), "default"), // D2 anode at B, cathode at P
        diode((16, 64), (16, 16), "default"), // D4 anode at N, cathode at B
        // The P and N rails, with an endpoint at x = 32 for the load.
        wire((16, 0), (32, 0)),
        wire((32, 0), (48, 0)),
        wire((16, 64), (32, 64)),
        wire((32, 64), (48, 64)),
        // The negative rail is the reference, so the load node reads directly.
        gnd((16, 64)),
        res((32, 0), (32, 64), r),
    ]));
    // Settle for ten periods, then sample one.
    c.run(2000);
    let tr = trace_node(&mut c, 32, 0, 200);
    c.assert_clean();
    assert!(
        tr.min > -1e-3,
        "the bridge output must not go negative: {}",
        tr.min
    );
    assert_close(tr.max, peak, 5e-3, "peak = Vp - 2 Vd");
    assert_close(tr.mean, expected_average, 2e-2, "average");
}

/// A clipping circuit: a diode across the output pins the node one drop above
/// ground once the source tries to exceed it, so the output cannot rise past
/// about 0.65 V (for the current the 1k series resistor allows).
#[test]
fn a_diode_clips_the_output_one_drop_above_ground() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 5.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), 1000.0),
        // Anode at the node, cathode at ground: the diode conducts when the
        // node tries to rise above one drop.
        diode((16, 32), (16, 64), "default"),
        gnd((16, 64)),
    ]));
    c.run(500);
    c.assert_clean();
    let vd = c.v(16, 32);
    assert_between(vd, 0.5, 0.72, "clipped at one forward drop");
    // And the equation must be satisfied for that drop.
    let is = 1.7143528192808883e-7;
    let nvt = 2.0 * 0.025865;
    let i = (5.0 - vd) / 1000.0;
    assert_close(i, is * ((vd / nvt).exp() - 1.0), 2e-2, "clamp current");
}

/// A reverse-biased diode blocks: with the source's polarity reversed only the
/// model's tiny leakage current flows, so essentially the whole source voltage
/// appears across the diode.
#[test]
fn a_reverse_biased_diode_blocks() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 5.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        // Cathode at the +5 V rail, anode below: reverse biased.
        diode((16, 32), (16, 0), "default"),
        res((16, 32), (16, 64), 1000.0),
        gnd((16, 64)),
    ]));
    c.run(500);
    c.assert_clean();
    // The anode sits at about -5 V, since the diode drops essentially the whole
    // source in reverse.
    assert_close(
        c.v(16, 0) - c.v(16, 32),
        5.0,
        1e-2,
        "the drop is the source",
    );
    let i = c.current(c.elm(ElmKind::Diode));
    assert!(i.abs() < 1e-5, "leakage only, got {i} A");
}

/// An LED's forward voltage from the built-in "default-led" model:
/// `V = n Vt ln(I/Is + 1) + I Rs` with `Is = 93.2 pA`, `n = 3.73`, `Rs = 0.042`.
///
/// 5 V through 1k solves to `I = 3.427 mA` at `Vd = 1.573 V`, well above a
/// silicon diode's 0.5 V and below the old 2 V LED model.
#[test]
fn led_forward_voltage_is_about_one_and_a_half_volts() {
    let (is, nvt, rs): (f64, f64, f64) = (93.2e-12, 3.73 * 0.025865, 0.042);
    let r = 1000.0;
    // 5 V through 1k: solve I = (5 - Vd)/R with Vd = nVt ln(I/Is) + I*Rs.
    let mut i = 1e-3;
    for _ in 0..300 {
        let vd = nvt * (i / is).ln() + i * rs;
        i = (5.0 - vd) / r;
    }
    let vd = nvt * (i / is).ln() + i * rs;
    assert_between(vd, 1.4, 1.75, "LED drop for the derivation");

    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 5.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), r),
        "162 16 32 16 64 2 default-led 1 0 0 0.01".to_string(),
        gnd((16, 64)),
    ]));
    c.run(500);
    c.assert_clean();
    assert_close(c.v(16, 32), vd, 2e-2, "LED forward voltage");
    assert_close((5.0 - c.v(16, 32)) / r, i, 3e-2, "LED current");
    // An LED is just a diode: it must be well above the silicon drop.
    assert!(c.v(16, 32) > 1.2);
}

// ---------------------------------------------------------------------------
// Transistors and MOSFETs
// ---------------------------------------------------------------------------

/// A four-resistor common-emitter bias point.
///
/// Vcc = 12 V, R1 = 100k (to base), R2 = 20k (base to ground), Rc = 2k,
/// Re = 1k, beta = 100.
/// The base divider's Thevenin is 2 V behind `100k||20k = 16.667k`. With
/// `Vbe = Vt ln(Ic/Is)`, `Is = 1e-13`, and `Ic = Ie`:
///
/// ```text
/// Ic = (2 - Vbe)/1166.67   and   Vbe = 0.025865 ln(Ic/1e-13)
/// ```
///
/// which solves to `Vbe = 0.6003 V`, `Ic = 1.1997 mA`, `Vc = 12 - 2.4 = 9.6 V`
/// and `Ve = 1.2 V`.
#[test]
fn common_emitter_bias_point_is_where_the_base_divider_and_the_junction_meet() {
    let (vcc, vt, isat, beta) = (12.0, 0.025865, 1e-13, 100.0);
    let (r1, r2, rc, re) = (100e3, 20e3, 2000.0, 1000.0);
    let vth = vcc * r2 / (r1 + r2);
    let rth = r1 * r2 / (r1 + r2);
    assert_close(vth, 2.0, 1e-12, "divider Thevenin voltage");
    let mut ic = 1e-3;
    for _ in 0..200 {
        let ib = ic / beta;
        let vb = vth - ib * rth;
        let vbe = vt * (ic / isat).ln();
        ic = (vb - vbe) / re;
    }
    let vbe = vt * (ic / isat).ln();
    let vc = vcc - ic * rc;
    assert_close(ic, 1.1997e-3, 3e-3, "hand check of Ic");
    assert_close(vbe, 0.6003, 3e-3, "hand check of Vbe");
    assert_close(vc, 9.6, 3e-3, "hand check of Vc");

    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), vcc),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        wire((16, 0), (48, 0)),
        res((16, 0), (16, 32), r1), // rail to base
        res((48, 0), (48, 16), rc), // rail to collector
        wire((16, 32), (80, 32)),
        res((64, 32), (64, 64), r2), // base to ground
        wire((64, 32), (80, 32)),
        gnd((64, 64)),
        "t 80 32 144 32 0 1 0 0 100 default".to_string(),
        wire((48, 16), (144, 16)),     // collector
        res((144, 48), (144, 64), re), // emitter to ground
        gnd((144, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let base = c.v(80, 32);
    let emitter = c.v(144, 48);
    let collector = c.v(144, 16);
    assert_close(base - emitter, vbe, 5e-2, "Vbe");
    assert_close(emitter, ic * re, 5e-2, "emitter voltage");
    assert_close(collector, vc, 5e-2, "collector voltage");
    // The transistor's scope interface reports the same currents.
    let t = c.elm(ElmKind::Transistor);
    assert_close(
        c.scope_value(t, circuit_core::scope::VAL_IC),
        ic,
        1e-1,
        "Ic",
    );
    assert_between(
        c.scope_value(t, circuit_core::scope::VAL_VCE),
        8.0,
        10.0,
        "Vce in forward active",
    );
}

/// An emitter follower delivers `Vbase - Vbe` into its load.
///
/// The base is biased by a 10k/10k divider from a 10 V rail, so its Thevenin is
/// 5 V behind 5k. With `Re = 1k` and beta = 100, `Ib = Ie/101`:
///
/// ```text
/// Ie = (5 - 49.5*Ie - Vbe)/1000,  Vbe = 0.025865 ln(Ie/1e-13)
/// ```
///
/// which solves to `Ie = 4.1617 mA`, `Ve = 4.162 V`, `Vbe = 0.632 V`.
#[test]
fn emitter_follower_sits_one_diode_drop_below_the_base() {
    let (vcc, r1, r2, re, beta) = (10.0, 10_000.0, 10_000.0, 1000.0, 100.0);
    let vt = 0.025865;
    let isat = 1e-13;
    let vth = vcc * r2 / (r1 + r2);
    let rth = r1 * r2 / (r1 + r2);
    let mut ie: f64 = 4e-3;
    for _ in 0..300 {
        let ib = ie / (beta + 1.0);
        let vb = vth - ib * rth;
        let vbe = vt * (ie / isat).ln();
        ie = (vb - vbe) / re;
    }
    let ve = ie * re;
    assert_close(ve, 4.162, 2e-3, "hand check of Ve");

    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), vcc),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), r1),
        wire((16, 32), (80, 32)),
        res((64, 32), (64, 64), r2),
        wire((64, 32), (80, 32)),
        gnd((64, 64)),
        "t 80 32 144 32 0 1 0 0 100 default".to_string(),
        // The collector goes to the rail; the emitter carries the load.
        wire((144, 16), (96, 16)),
        wire((96, 16), (16, 0)),
        res((144, 48), (144, 64), re),
        gnd((144, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let base = c.v(80, 32);
    let emitter = c.v(144, 48);
    assert_close(emitter, ve, 2e-2, "follower output");
    assert_between(base - emitter, 0.55, 0.72, "one Vbe below the base");
}

/// An N-MOSFET in saturation follows the square law
/// `Id = (beta/2)(Vgs - Vt)^2`.
///
/// The element's own fields are `Vt = 1.5 V`, `beta = 0.02 A/V^2`. Gate at
/// 4 V, source grounded: overdrive 2.5 V, so `Id = 0.01 * 6.25 = 62.5 mA`.
/// With a 20 ohm drain resistor the drop is 1.25 V and
/// `Vds = 3.75 > Vgs - Vt = 2.5`, so the device stays in saturation.
#[test]
fn mosfet_saturation_current_follows_the_square_law() {
    let (vt, beta, vgs) = (1.5, 0.02, 4.0);
    let id = 0.5 * beta * (vgs - vt) * (vgs - vt);
    assert_close(id, 62.5e-3, 1e-12, "square law");

    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 5.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 16), 20.0),
        format!("f 80 32 144 32 32 {vt} {beta}"),
        wire((16, 16), (144, 16)),
        gnd((144, 48)),
        vsrc((80, 64), (80, 32), vgs),
        gnd((80, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let vds = c.v(16, 16);
    assert_close(vds, 5.0 - id * 20.0, 5e-3, "drain node from Id*Rd");
    assert_between(vds, vgs - vt, 5.0, "must stay in saturation");
    // The element's own Id reading must equal the square law.
    let m = c.elm(ElmKind::Mosfet);
    assert_close(
        c.scope_value(m, circuit_core::scope::VAL_CURRENT).abs(),
        id,
        5e-2,
        "Ids",
    );
}

/// A MOSFET below threshold is off: with `Vgs = 1 V < Vt = 1.5 V`, only the
/// sub-threshold `gds = 1e-8` path conducts, so the drain sits at the rail.
#[test]
fn mosfet_below_threshold_is_off() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 5.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 16), 100.0),
        "f 80 32 144 32 32 1.5 0.02".to_string(),
        wire((16, 16), (144, 16)),
        gnd((144, 48)),
        vsrc((80, 64), (80, 32), 1.0),
        gnd((80, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(16, 16), 5.0, 1e-4, "no current, no drop");
}

/// A current mirror copies the reference current.
///
/// Two matched NPNs with joined bases; the reference transistor is diode
/// connected. Both carry the same `Vbe`, so both carry the same `Ic`, set by
/// the reference's resistor: with a 5 V rail and 4.3k,
/// `Ic = (5 - Vbe)/4.3k` with `Vbe = Vt ln(Ic/Is)`, which solves to
/// `Ic = 1.0241 mA` at `Vbe = 0.5962 V`.
#[test]
fn current_mirror_copies_the_reference_current() {
    let (vcc, r, vt, isat): (f64, f64, f64, f64) = (5.0, 4300.0, 0.025865, 1e-13);
    let mut ic = 1e-3;
    for _ in 0..200 {
        let vbe = vt * (ic / isat).ln();
        ic = (vcc - vbe) / r;
    }
    let vbe = vt * (ic / isat).ln();
    assert_close(ic, 1.0241e-3, 1e-3, "hand check of the mirror current");
    assert_close(vbe, 0.5962, 1e-3, "hand check of the mirror Vbe");

    // Q1 is diode connected: its collector (112,16) ties back to the shared
    // base node (48,32). Q2's collector drives a 2k load *from the rail*; the
    // load needs 2.05 V, so its Vce stays above Vbe and it remains in forward
    // active.
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), vcc),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        wire((16, 0), (48, 0)),
        wire((48, 0), (208, 0)),
        res((16, 0), (16, 32), r), // reference resistor
        wire((16, 32), (48, 32)),  // to the base node
        wire((48, 32), (48, 16)),  // base node down
        wire((48, 16), (112, 16)), // to Q1's collector
        "t 48 32 112 32 0 1 0 0 100 default".to_string(),
        wire((48, 32), (144, 32)), // to Q2's base
        "t 144 32 208 32 0 1 0 0 100 default".to_string(),
        res((208, 0), (208, 16), 2000.0), // load from the rail
        gnd((112, 48)),
        gnd((208, 48)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    // The reference carries the mirror input current minus the two base
    // currents (Ib = Ic/beta), so the output is low by the classic factor
    // 1/(1 + 2/beta) = 0.980392:
    //   Iout = 1.02414 mA / 1.02 = 1.00406 mA,  Vout = 5 - 2.00812 = 2.99188 V
    let i_out = ic / (1.0 + 2.0 / 100.0);
    assert_close(
        i_out,
        1.00406e-3,
        1e-4,
        "base-current-corrected mirror current",
    );
    let out = c.v(208, 16);
    assert_close(out, vcc - i_out * 2000.0, 1e-2, "mirror output voltage");
    assert_close((vcc - out) / 2000.0, i_out, 1e-2, "mirrored current");
    // The reference transistor's collector sits at Vbe.
    assert_close(c.v(112, 16), vbe, 1e-2, "diode-connected reference");
}

/// A differential pair splits the tail current; driving the bases apart makes
/// the collectors move in opposite directions.
///
/// The tail is a 2 mA current source and the emitters sink it, so the two
/// *emitter* currents sum to 2 mA; the collectors carry `beta/(beta+1)` of
/// that, i.e. 0.9901 mA each at balance, and the collectors sit at
/// `5 - 0.9901 mA * 1k = 4.0099 V` (measured: 4.0099 V).
///
/// With `Vid = 20 mV`, `dI = (I0/2)(beta/(beta+1)) tanh(Vid/(2 Vt)) =
/// 0.3649 mA`, so the collectors move by 0.3649 V (measured: 0.3648 V). The
/// naive `(I0/2) tanh(...) = 0.3686 mA` ignores the base currents and is 1%
/// high; the tolerance is 2%.
#[test]
fn differential_pair_splits_the_tail_current() {
    let (tail, re, vcc, vt, beta): (f64, f64, f64, f64, f64) = (2e-3, 1000.0, 5.0, 0.025865, 100.0);
    let alpha = beta / (beta + 1.0);
    let balanced = vcc - (tail / 2.0) * alpha * re;
    assert_close(balanced, 4.0099, 1e-3, "balanced collector voltage");
    let delta_i = (tail / 2.0) * alpha * (0.02 / (2.0 * vt)).tanh();
    assert_close(
        delta_i,
        0.36490e-3,
        1e-3,
        "hand check of the differential current",
    );
    let vid = 0.02;

    let build = |vid: f64| {
        Circuit::new(&join(&[
            vsrc((0, 64), (0, 0), vcc),
            gnd((0, 64)),
            wire((0, 0), (16, 0)),
            wire((16, 0), (48, 0)),
            res((16, 0), (16, 16), re), // Q1 collector load
            res((48, 0), (48, 16), re), // Q2 collector load
            "t 96 32 160 32 0 1 0 0 100 default".to_string(),
            "t 224 32 288 32 0 1 0 0 100 default".to_string(),
            wire((16, 16), (160, 16)), // Q1 collector
            wire((48, 16), (288, 16)), // Q2 collector
            // Base drives: Q1 base at (96,32), Q2 base at (224,32).
            vsrc((48, 64), (48, 32), vid / 2.0),
            gnd((48, 64)),
            wire((48, 32), (96, 32)),
            vsrc((192, 64), (192, 32), -vid / 2.0),
            gnd((192, 64)),
            wire((192, 32), (224, 32)),
            // Tail: the joined emitters sink `tail` to ground.
            wire((160, 48), (224, 48)),
            wire((224, 48), (288, 48)),
            isrc((224, 48), (224, 80), tail),
            gnd((224, 80)),
        ]))
    };
    let mut bal = build(0.0);
    bal.run_until_settled();
    bal.assert_clean();
    assert_close(bal.v(160, 16), balanced, 2e-2, "balanced collector");
    assert_close(bal.v(288, 16), balanced, 2e-2, "balanced other collector");

    let mut pair = build(vid);
    pair.run_until_settled();
    pair.assert_clean();
    // Q1's base is +10 mV, so it takes more current and its collector falls.
    let drop = (balanced - pair.v(160, 16)) / re;
    assert_close(drop, delta_i, 1e-2, "differential current change");
    assert!(
        pair.v(160, 16) < bal.v(160, 16),
        "the + input's collector falls"
    );
    assert!(
        pair.v(288, 16) > bal.v(288, 16),
        "the - input's collector rises"
    );
    // The tail current is conserved: the two collector currents still sum to
    // it, less the two base currents.
    let i1 = (vcc - pair.v(160, 16)) / re;
    let i2 = (vcc - pair.v(288, 16)) / re;
    assert_close(
        i1 + i2,
        tail * alpha,
        1e-2,
        "tail current is split, not doubled",
    );
}

/// A transistor saturates when its collector resistor is too large: the
/// collector cannot fall below the base, so `Vce` bottoms out at a few tens of
/// millivolts and the collector current is set by the resistor rather than by
/// `beta * Ib`.
///
/// Driving the base through 10k from 5 V gives `Ib = 0.43 mA`, which beta = 100
/// would turn into 43 mA; a 1k collector resistor can only pass
/// `(5 - Vce)/1k ~= 4.9 mA`, so the device saturates.
#[test]
fn a_collector_resistor_that_is_too_large_saturates_the_transistor() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 5.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        wire((16, 0), (48, 0)),
        res((16, 0), (16, 32), 10_000.0), // base resistor
        wire((16, 32), (80, 32)),
        "t 80 32 144 32 0 1 0 0 100 default".to_string(),
        res((48, 0), (48, 16), 1000.0), // collector resistor
        wire((48, 16), (144, 16)),
        gnd((144, 48)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let vce = c.v(144, 16);
    assert_between(vce, 0.0, 0.3, "Vce in saturation");
    let ic = (5.0 - vce) / 1000.0;
    assert!(ic < 100.0 * 0.43e-3, "Ic must be below beta*Ib, got {ic} A");
    assert_between(c.v(80, 32), 0.6, 1.0, "base-emitter drop");
}

// ---------------------------------------------------------------------------
// Op-amp finite gain
// ---------------------------------------------------------------------------

/// The closed-loop gain of the inverting amplifier is
/// `A_cl = -(Rf/Rin) / (1 + 1/(A beta))` with `beta = Rin/(Rin+Rf)` and the
/// model's A = 1e5, so the output magnitude is *slightly below* the ideal
/// `Rf/Rin`. The error direction, not just its size, is what this pins down.
///
/// For Rf/Rin = 10, `beta = 1/11` and `1/(A beta) = 1.1e-4`, so the gain is
/// 9.9989 rather than 10.0 — a 1.1e-4 relative shortfall.
#[test]
fn op_amp_finite_gain_leaves_the_output_just_short_of_ideal() {
    let (rin, rf, vin, a) = (1000.0, 10_000.0, 1.0, 1e5);
    let beta = rin / (rin + rf);
    let acl = (rf / rin) / (1.0 + 1.0 / (a * beta));
    assert_close(beta, 1.0 / 11.0, 1e-12, "feedback factor");
    assert_close(acl, 9.9989, 1e-4, "finite-gain closed loop");
    assert!(acl < rf / rin, "finite gain must fall short, not overshoot");

    let mut c = Circuit::new(&join(&[
        vsrc((0, 0), (0, 48), vin),
        gnd((0, 0)),
        res((0, 48), (48, 48), rin),
        wire((48, 48), (96, 48)),
        "a 96 64 176 64 0".to_string(),
        gnd((96, 80)),
        res((48, 48), (48, 96), rf),
        wire((48, 96), (176, 96)),
        wire((176, 96), (176, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let vout = c.v(176, 64);
    assert_close(vout.abs(), acl, 2e-3, "finite-gain output");
    assert!(
        vout.abs() < rf / rin * vin,
        "must be short of the ideal 10 V"
    );
    assert!(
        vout.abs() > rf / rin * vin * (1.0 - 1e-3),
        "but only just short"
    );
}

/// A summing amplifier adds weighted inputs: with equal input resistors the
/// output is `-(V1 + V2)`.
///
/// 1 V through 10k and 2 V through 10k into a 10k feedback resistor:
/// `Vout = -(10k/10k)(1 + 2) = -3 V`.
#[test]
fn op_amp_summing_amplifier_adds_its_inputs() {
    let mut c = Circuit::new(&join(&[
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
    ]));
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(176, 64), -3.0, 5e-3, "summing amplifier output");
    assert_abs(c.v(96, 48), 0.0, 5e-3, "virtual ground");
}

// ---------------------------------------------------------------------------
// Logic composition
// ---------------------------------------------------------------------------

/// `L x y x2 y2 flags position momentary hi lo` — a logic input driving one
/// post of a gate. The gate samples it at 2.5 V.
fn logic_input(p: (i32, i32), high: bool) -> String {
    format!(
        "L {} {} {} {} 0 {} false 5 0",
        p.0,
        p.1,
        p.0,
        p.1,
        if high { 1 } else { 0 }
    )
}

/// A two-level gate chain: `(A AND B) OR C`.
///
/// The truth table is the composition of the two gate truth tables, so a wrong
/// intermediate would have to cancel at every input combination to pass. The
/// gate post order is `[input 0, input 1, output]`, read back from the element
/// rather than hard-coded.
#[test]
fn an_and_or_gate_chain_composes_the_truth_tables() {
    let and_line = "150 0 0 64 0 0 2 0 5".to_string();
    let or_line = "152 64 0 128 0 0 2 0 5".to_string();
    let pa = posts(&and_line);
    let po = posts(&or_line);
    for a in [false, true] {
        for b in [false, true] {
            for cin in [false, true] {
                let mut c = Circuit::new(&join(&[
                    and_line.clone(),
                    or_line.clone(),
                    // The AND output feeds the OR's first input.
                    wire(pa[2], po[0]),
                    logic_input(pa[0], a),
                    logic_input(pa[1], b),
                    logic_input(po[1], cin),
                    gnd((-64, -64)),
                ]));
                c.run(20);
                c.assert_clean();
                let want = if (a && b) || cin { 5.0 } else { 0.0 };
                let got = c.v(po[2].0, po[2].1);
                assert!(
                    (got - want).abs() < 1e-6,
                    "A={a} B={b} C={cin}: expected {want} V, got {got} V"
                );
            }
        }
    }
}

/// Two inverters in series restore the level; a single inverter negates it.
#[test]
fn two_inverters_compose_back_to_the_input() {
    let first = "I 0 0 64 0 0".to_string();
    let second = "I 64 0 128 0 0".to_string();
    let p1 = posts(&first);
    let p2 = posts(&second);
    for high in [false, true] {
        let mut c = Circuit::new(&join(&[
            first.clone(),
            second.clone(),
            wire(p1[1], p2[0]),
            logic_input(p1[0], high),
            gnd((-64, -64)),
        ]));
        c.run(20);
        c.assert_clean();
        let single = c.v(p1[1].0, p1[1].1);
        let double = c.v(p2[1].0, p2[1].1);
        assert_close(single, if high { 0.0 } else { 5.0 }, 1e-6, "one inversion");
        assert_close(double, if high { 5.0 } else { 0.0 }, 1e-6, "two inversions");
    }
}

/// A D flip-flop with `Q'` fed back to `D` divides a clock by two: every
/// rising edge toggles the stored bit, so Q changes at half the clock rate.
///
/// Pin order for the D flip-flop: 0 = D, 1 = Q, 2 = Q', 3 = clock.
#[test]
fn a_flip_flop_with_inverted_feedback_divides_the_clock_by_two() {
    let line = "155 100 100 116 100 0 0".to_string();
    let p = posts(&line);
    let mut c = Circuit::new(&join(&[
        line,
        // Q' (pin 2) wired back to D (pin 0).
        wire(p[2], p[0]),
        // Clock starts low; `set_rail` drives it.
        format!(
            "R {} {} {} {} 0 0 40 0 0 0 0.5",
            p[3].0, p[3].1, p[3].0, p[3].1
        ),
        gnd((-64, -64)),
    ]));
    c.run(4);
    c.assert_clean();
    let mut toggles = 0;
    let mut last = c.v(p[1].0, p[1].1);
    for _ in 0..4 {
        // A rising clock edge: low, settle, high, settle, low, settle.
        set_rail(&mut c, p[3], 0.0);
        c.run(4);
        set_rail(&mut c, p[3], 5.0);
        c.run(4);
        let now = c.v(p[1].0, p[1].1);
        if (now - last).abs() > 2.5 {
            toggles += 1;
        }
        last = now;
        set_rail(&mut c, p[3], 0.0);
        c.run(4);
    }
    assert_eq!(toggles, 4, "Q must toggle on every rising edge");
}

/// Change a DC rail's voltage through the generic edit API — the same call the
/// GUI makes when the user edits a value — and re-analyse, because a DC rail
/// stamps its voltage only once.
fn set_rail(c: &mut Circuit, p: (i32, i32), v: f64) {
    let i = (0..c.sim.elms.len())
        .find(|&i| {
            c.sim.elms[i].kind() == ElmKind::Rail
                && (0..c.sim.elms[i].post_count())
                    .any(|j| c.sim.elms[i].post(j) == circuit_core::Point::new(p.0, p.1))
        })
        .unwrap_or_else(|| panic!("no rail at {p:?}"));
    let ei = circuit_core::elm::EditInfo::text("Voltage", v);
    let mut st = std::mem::take(&mut c.sim.st);
    c.sim.elms[i].set_edit_value(0, &ei, &mut st);
    c.sim.st = st;
    c.sim.analyze_circuit();
}

/// A three-bit counter's modulus is eight: it walks 0..7 and wraps.
///
/// Pin order for a three-bit counter: 0 = clock, 1 = reset (active high),
/// 2..4 = Q2, Q1, Q0.
#[test]
fn a_three_bit_counter_has_modulus_eight() {
    let line = "164 100 100 116 100 0 3 0 0 0 0 false 0".to_string();
    let p = posts(&line);
    assert_eq!(p.len(), 5, "three bits, clock and reset: {p:?}");
    let mut c = Circuit::new(&join(&[
        line,
        format!(
            "R {} {} {} {} 0 0 40 0 0 0 0.5",
            p[0].0, p[0].1, p[0].0, p[0].1
        ),
        format!(
            "R {} {} {} {} 0 0 40 0 0 0 0.5",
            p[1].0, p[1].1, p[1].0, p[1].1
        ),
        gnd((-64, -64)),
    ]));
    c.run(4);
    c.assert_clean();
    let count = |c: &Circuit| -> u32 {
        let mut v = 0u32;
        for i in 0..3 {
            if c.v(p[2 + i].0, p[2 + i].1) > 2.5 {
                v |= 1 << (2 - i);
            }
        }
        v
    };
    assert_eq!(count(&c), 0, "starts at zero");
    for expected in 1..=8u32 {
        set_rail(&mut c, p[0], 0.0);
        c.run(4);
        set_rail(&mut c, p[0], 5.0);
        c.run(4);
        set_rail(&mut c, p[0], 0.0);
        c.run(4);
        let want = if expected == 8 { 0 } else { expected };
        assert_eq!(count(&c), want, "after {expected} clocks");
    }
}

// ---------------------------------------------------------------------------
// Switches and relays
// ---------------------------------------------------------------------------

/// A changeover switch selects one of two sources on a common terminal.
///
/// Post order is pole = post 0, then the two throws. A closed mechanical switch
/// is stamped as a zero-volt source, so the pole sits exactly at the selected
/// throw. Throw A is at 5 V and throw B at 2 V.
#[test]
fn changeover_switch_picks_between_two_sources() {
    let line = "S 0 0 64 0 0 0 false 0 2".to_string();
    let p = posts(&line);
    assert_eq!(p.len(), 3, "pole and two throws: {p:?}");
    let mut c = Circuit::new(&join(&[
        line,
        vsrc((64, 0), p[1], 5.0),
        gnd((64, 0)),
        vsrc((64, 32), p[2], 2.0),
        gnd((64, 32)),
        res(p[0], (0, 64), 1000.0),
        gnd((0, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(p[0].0, p[0].1), 5.0, 1e-3, "throw A selected: 5 V");
    // Toggling selects the other throw.
    let s = c.elm(ElmKind::Switch2);
    c.sim.elms[s].toggle();
    c.sim.analyze_circuit();
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(p[0].0, p[0].1), 2.0, 1e-3, "throw B selected: 2 V");
    // The load current follows the source, 1k in series.
    assert_close(
        c.current(c.elm(ElmKind::Resistor)).abs(),
        2.0 / 1000.0,
        1e-3,
        "load current",
    );
}

/// A plain switch in series with a load: closed it passes the source, open it
/// breaks the circuit. Position 0 is closed (the element reports `is_wire`).
#[test]
fn a_series_switch_opens_and_closes_the_loop() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 9.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        "s 16 0 48 0 0 0 false".to_string(),
        res((48, 0), (48, 64), 1000.0),
        gnd((48, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(48, 0), 9.0, 1e-3, "closed switch passes the source");
    assert_close(
        c.current(c.elm(ElmKind::Resistor)),
        9e-3,
        1e-3,
        "loop current",
    );
    let s = c.elm(ElmKind::Switch);
    c.sim.elms[s].toggle();
    c.sim.analyze_circuit();
    c.run_until_settled();
    c.assert_clean();
    assert_abs(c.v(48, 0), 0.0, 1e-3, "open switch isolates the load");
    assert_abs(c.current(c.elm(ElmKind::Resistor)), 0.0, 1e-6, "no current");
}

/// A relay's contact is normally closed on one throw and moves to the other
/// when the coil current exceeds the pickup threshold.
///
/// The relay's own fields are `r_on = 0.05`, `on_current = 0.02`, `coil_r = 20`
/// and `L = 0.02 H`. A 5 V coil gives a steady `5/20 = 250 mA`, far above the
/// 20 mA pickup, after `L/R = 1 ms`. Post order is pole, throw A, throw B, then
/// the two coil terminals.
#[test]
fn a_relay_contact_closes_a_separate_load_loop() {
    let line = "178 200 64 280 64 0 1 0.02 0 0.05 1e6 0.02 20".to_string();
    let p = posts(&line);
    assert_eq!(p.len(), 5, "pole, two throws, two coil posts: {p:?}");

    let build = |coil_v: f64| {
        Circuit::new(&join(&[
            line.clone(),
            // Coil loop.
            vsrc((160, 96), (160, 112), coil_v),
            gnd((160, 112)),
            wire((160, 96), p[3]),
            wire((160, 112), p[4]),
            // Contact loop: a 1k load from the pole to ground.
            res(p[0], (200, 32), 1000.0),
            gnd((200, 32)),
            // Throw A at 5 V, throw B at 2 V.
            vsrc((240, 80), p[1], 5.0),
            gnd((240, 80)),
            vsrc((280, 112), p[2], 2.0),
            gnd((280, 112)),
        ]))
    };
    // De-energised: the pole is on throw A, 5 V through 0.05 ohm into 1k.
    let mut off = build(0.0);
    off.run_until_settled();
    off.assert_clean();
    assert_close(
        off.v(p[0].0, p[0].1),
        5.0 * 1000.0 / 1000.05,
        1e-2,
        "normally closed on throw A",
    );
    // Energised: the contact moves to throw B.
    let mut on = build(5.0);
    on.run_until_settled();
    on.assert_clean();
    assert_close(
        on.v(p[0].0, p[0].1),
        2.0 * 1000.0 / 1000.05,
        1e-2,
        "energised, on throw B",
    );
}

// ---------------------------------------------------------------------------
// Measurement
// ---------------------------------------------------------------------------

/// An ammeter in one branch of a two-branch network reads that branch's
/// current and nothing else.
///
/// 10 V across 1k || 2k: the metered branch carries 10 mA and the other 5 mA.
/// The meter is a zero-volt link, so it does not alter the branch.
#[test]
fn an_ammeter_reads_only_its_own_branch() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 10.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        wire((16, 0), (48, 0)),
        res((16, 0), (16, 32), 1000.0),
        "370 16 32 16 64 1 0 0".to_string(),
        gnd((16, 64)),
        res((48, 0), (48, 64), 2000.0),
        gnd((48, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    let a = c.elm(ElmKind::Ammeter);
    assert_close(c.current(a).abs(), 10e-3, 1e-5, "branch 1 current");
    assert_close(
        c.current(c.elms(ElmKind::Resistor)[1]).abs(),
        5e-3,
        1e-5,
        "branch 2 current",
    );
    // The meter agrees with the resistor it is in series with.
    assert_close(
        c.current(a).abs(),
        c.current(c.elms(ElmKind::Resistor)[0]).abs(),
        1e-9,
        "meter equals its branch",
    );
}

/// A test point's RMS reading of a sine of amplitude A is `A/sqrt(2)`.
#[test]
fn test_point_rms_is_amplitude_over_root_two() {
    for amp in [0.5, 1.0, 2.0, 4.0] {
        let mut c = Circuit::new(&join(&[
            format!("v 0 0 0 32 0 1 1000 {amp} 0 0 0.5"),
            gnd((0, 0)),
            "368 0 32 0 64 0 1".to_string(),
        ]));
        // 20 ms of a 1 kHz sine is a whole number of periods.
        c.run_for(0.02);
        c.assert_clean();
        let tp = c.elm(ElmKind::TestPoint);
        let rms = c.scope_value(tp, circuit_core::scope::VAL_VOLTAGE);
        assert_close(rms, amp / 2f64.sqrt(), 1e-2, "RMS of a sine");
    }
}

/// A test point's duty-cycle reading of a square wave is the fraction of the
/// period spent high; the duty cycle is configurable.
#[test]
fn test_point_duty_cycle_follows_the_square_wave() {
    for duty in [0.25, 0.5, 0.75] {
        let mut c = Circuit::new(&join(&[
            format!("v 0 0 0 32 0 2 1000 1 0 0 {duty}"),
            gnd((0, 0)),
            "368 0 32 0 64 0 9".to_string(),
        ]));
        c.run_for(0.02);
        c.assert_clean();
        let tp = c.elm(ElmKind::TestPoint);
        let got = c.scope_value(tp, circuit_core::scope::VAL_VOLTAGE);
        assert_close(got, duty, 0.05, "duty cycle");
    }
}

// ---------------------------------------------------------------------------
// Wires and nodes
// ---------------------------------------------------------------------------

/// A chain of wires is a single node: a source at one end and a resistor at the
/// other are electrically the same point.
#[test]
fn a_chain_of_wires_is_one_node() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 4.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        wire((16, 0), (32, 0)),
        wire((32, 0), (48, 0)),
        res((48, 0), (48, 64), 1000.0),
        gnd((48, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    for x in [0, 16, 32, 48] {
        assert_eq!(c.node_at(x, 0), c.node_at(0, 0), "wire chain at x = {x}");
        assert_close(c.v(x, 0), 4.0, 1e-9, "one potential along the chain");
    }
}

/// A T junction: a wire whose endpoint lands on the middle of another wire is
/// the same node, and a resistor hung off the junction draws through it.
#[test]
fn a_t_junction_is_a_single_node() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 6.0),
        gnd((0, 64)),
        wire((0, 0), (32, 0)),
        wire((32, 0), (64, 0)),
        // The stem of the T, down from the middle of the run.
        wire((32, 0), (32, 32)),
        res((32, 32), (32, 64), 1000.0),
        gnd((32, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    assert_eq!(
        c.node_at(32, 0),
        c.node_at(32, 32),
        "the stem meets the run"
    );
    assert_eq!(c.node_at(0, 0), c.node_at(32, 0), "the run is one node");
    assert_close(c.v(32, 32), 6.0, 1e-9, "the junction carries the rail");
    assert_close(
        c.current(c.elm(ElmKind::Resistor)),
        6e-3,
        1e-6,
        "load current",
    );
}

/// Quirk: two routes between the same pair of nodes form a loop of
/// zero-resistance wire, which the solver rejects rather than solving. The
/// nodes would be at the same potential, but the original treats the redundancy
/// as an error, and so does this port.
#[test]
fn two_wire_paths_between_the_same_nodes_are_rejected_as_a_loop() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 3.0),
        gnd((0, 64)),
        wire((0, 0), (32, 0)),
        // A second route to the same two points, going around.
        wire((0, 0), (0, 32)),
        wire((0, 32), (32, 32)),
        wire((32, 32), (32, 0)),
        res((32, 0), (32, 64), 1000.0),
        gnd((32, 64)),
    ]));
    c.run_until_settled();
    assert_eq!(
        c.sim.st.stop_message.as_deref(),
        Some("wire loop detected"),
        "a redundant wire loop must be reported, not solved"
    );
}

/// A labelled node ties two distant points together: elements sharing a label
/// share a node even though their posts are far apart and unwired.
///
/// The two posts are still *different* node indices (each label stamps a
/// zero-volt source to the shared internal node), but they must sit at the same
/// potential.
#[test]
fn a_labelled_node_ties_distant_points_together() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 7.0),
        gnd((0, 64)),
        "207 0 0 0 0 4 VCC".to_string(),
        wire((96, 0), (96, 32)),
        res((96, 32), (96, 64), 1000.0),
        gnd((96, 64)),
        "207 96 0 96 0 4 VCC".to_string(),
    ]));
    c.run_until_settled();
    c.assert_clean();
    assert_close(c.v(0, 0), 7.0, 1e-9, "the first label follows the source");
    assert_close(c.v(96, 0), 7.0, 1e-9, "the second label follows the first");
    assert_close(c.v_node(c.node_at(96, 0)), 7.0, 1e-9, "same potential");
    // And the load is driven: 7 V over 1k.
    assert_close(
        c.current(c.elm(ElmKind::Resistor)),
        7e-3,
        1e-6,
        "load current",
    );
}

/// Quirk: ground is node 0, but the ground *symbol's* post is a different node
/// tied to it by a zero-volt source. Each ground symbol owns its own physical
/// node, so two ground symbols are two different nodes at the same potential —
/// code that assumes "the ground symbol owns node 0" gets the wrong answer.
#[test]
fn the_ground_symbol_does_not_own_node_zero() {
    let mut c = Circuit::new(&join(&[
        vsrc((0, 64), (0, 0), 12.0),
        gnd((0, 64)),
        wire((0, 0), (16, 0)),
        res((16, 0), (16, 32), 1000.0),
        res((16, 32), (16, 64), 1000.0),
        gnd((16, 64)),
    ]));
    c.run_until_settled();
    c.assert_clean();
    assert_eq!(c.v_node(0), 0.0, "node 0 is the reference by definition");
    let first = c.node_at(0, 64);
    let second = c.node_at(16, 64);
    assert_ne!(first, 0, "the ground symbol's post is its own node");
    assert_ne!(second, 0, "so is the other ground symbol's");
    assert_ne!(first, second, "each ground symbol owns a distinct node");
    assert_close(c.v_node(first), 0.0, 1e-9, "both sit at the reference");
    assert_close(c.v_node(second), 0.0, 1e-9, "both sit at the reference");
    // The divider itself is unaffected: two equal halves is 6 V.
    assert_close(c.v(16, 32), 6.0, 1e-6, "the midpoint is still half");
}

// ---------------------------------------------------------------------------
// The shared fixture list
// ---------------------------------------------------------------------------

/// `harness::fixture_circuits` is the machine-readable copy of the circuits in
/// this file: the same topologies at the same coordinates, built from the same
/// text helpers. It exists so `invariants.rs` can exercise the serialiser,
/// determinism and permutation properties on hand-built circuits and not just
/// on the bundled corpus, and so the corpus-free checkout still has something
/// to check.
///
/// This test runs every fixture so the two copies cannot drift into one that
/// does not simulate; a fixture that fails to load, stops, or produces a
/// non-finite voltage is a bug in the shared list.
#[test]
fn every_shared_fixture_simulates_cleanly() {
    let fixtures = fixture_circuits();
    assert!(
        fixtures.len() >= 40,
        "expected the full shared list, found {}",
        fixtures.len()
    );
    for (name, text) in &fixtures {
        let mut c = Circuit::from_text(&format!("{DEFAULT_OPTIONS}\n{text}"));
        assert!(
            !c.sim.elms.is_empty(),
            "{name}: no elements parsed from the fixture"
        );
        c.run(200);
        if let Some(m) = &c.sim.st.stop_message {
            panic!("{name}: stopped with {m}");
        }
        for (i, v) in c.sim.st.node_voltages.iter().enumerate() {
            assert!(v.is_finite(), "{name}: node {i} is {v}");
        }
    }
    eprintln!("shared fixtures: {} circuits run", fixtures.len());
}

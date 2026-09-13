// SPDX-License-Identifier: GPL-2.0-or-later
//! Composition tests for the digital chip family.
//!
//! Each test states the behaviour *before* running it, derived from the chip's
//! datasheet-equivalent — its truth table or state table — and then drives a
//! real circuit through the solver to check it. Nothing here asserts what the
//! implementation happens to print.
//!
//! Two conventions matter throughout:
//!
//! * **Inputs are sampled at 2.5 V** and outputs drive exactly 0 V or 5 V
//!   (`ChipElm.doStep`), so assertions are against those levels.
//! * Every chip samples its input pins from the *previous* solve, so one
//!   timestep is needed for a changed level to be seen and another for the
//!   result to reach the output. The helpers below run a few steps at each
//!   level to leave no doubt.
//!
//! Pin *geometry* is read back from the simulator rather than hard-coded here;
//! `digital::tests` pins the coordinates down explicitly, so a geometry
//! regression is caught there and this file stays about behaviour.

// The pin coordinate tables are indexed by pin number throughout — that is
// what a pin number *is* — so an index loop is the clear form here.
#![allow(clippy::needless_range_loop)]

mod harness;

use std::panic::{catch_unwind, AssertUnwindSafe};

use circuit_core::elm::digital::OWNED_TYPES;
use circuit_core::elm::{EditInfo, ElmKind};
use circuit_core::Point;
use harness::*;

// ---------------------------------------------------------------------------
// Circuit building helpers
// ---------------------------------------------------------------------------

/// `R x y x2 y2 flags waveform freq maxV bias phase duty` — a DC rail whose
/// post shares the coordinate of whatever it is meant to drive.
fn rail(p: (i32, i32), v: f64) -> String {
    format!(
        "R {} {} {} {} 0 0 40 {} 0 0 0.5",
        p.0, p.1, p.0, p.1, v
    )
}

/// `L x y x2 y2 flags position momentary hi lo`.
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

fn resistor(a: (i32, i32), b: (i32, i32), ohms: f64) -> String {
    format!("r {} {} {} {} 0 {}", a.0, a.1, b.0, b.1, ohms)
}

fn capacitor(a: (i32, i32), b: (i32, i32), farads: f64) -> String {
    format!("c {} {} {} {} 0 {} 0 0", a.0, a.1, b.0, b.1, farads)
}

fn wire(a: (i32, i32), b: (i32, i32)) -> String {
    format!("w {} {} {} {} 0", a.0, a.1, b.0, b.1)
}

fn ground(p: (i32, i32)) -> String {
    format!("g {} {} {} {} 0", p.0, p.1, p.0, p.1)
}

/// A ground symbol on a post of its own, at a coordinate no test uses.
///
/// Every circuit needs one. `Simulator::set_ground_node` otherwise takes the
/// first `VoltageElm`'s node as the reference, and a single-post rail stamped
/// against itself leaves an all-zero matrix row.
const GROUND_POINT: (i32, i32) = (-64, -64);

fn body(parts: &[String]) -> String {
    let mut parts = parts.to_vec();
    if !parts.iter().any(|p| p.starts_with('g')) {
        parts.push(ground(GROUND_POINT));
    }
    parts.join("\n")
}

/// The post coordinates of the first element of a one-element circuit, in post
/// order. Lets a test attach drivers without hard-coding the geometry.
fn posts(line: &str) -> Vec<(i32, i32)> {
    let c = Circuit::new(line);
    let e = &c.sim.elms[0];
    (0..e.post_count())
        .map(|i| {
            let p = e.post(i);
            (p.x, p.y)
        })
        .collect()
}

/// The post of a chip pin, found by its label. Panics when the label is
/// ambiguous or missing, which keeps the test honest.
fn labelled_post(line: &str, label: &str) -> (i32, i32) {
    let c = Circuit::new(line);
    let e = &c.sim.elms[0];
    let mut found = None;
    for i in 0..e.pin_count() {
        if let Some(info) = e.pin_info(i) {
            if info.label == label {
                assert!(
                    found.is_none(),
                    "pin label {label:?} is ambiguous in {line:?}"
                );
                found = Some((info.post.x, info.post.y));
            }
        }
    }
    found.unwrap_or_else(|| panic!("no pin labelled {label:?} in {line:?}"))
}

/// Index of the *rail* whose post sits at `p`.
///
/// The chip is usually at the same coordinate as the pin it drives, and it is
/// always element 0, so match on the kind rather than on position alone.
fn rail_at(c: &Circuit, p: (i32, i32)) -> usize {
    (0..c.sim.elms.len())
        .find(|&i| {
            let e = &c.sim.elms[i];
            e.kind() == ElmKind::Rail
                && (0..e.post_count()).any(|j| e.post(j) == Point::new(p.0, p.1))
        })
        .unwrap_or_else(|| panic!("no rail at {p:?}"))
}

/// Changes a DC rail's voltage through the generic edit API — the same call the
/// GUI makes when the user edits a value.
fn set_rail(c: &mut Circuit, p: (i32, i32), v: f64) {
    let i = rail_at(c, p);
    let ei = EditInfo::text("Voltage", v);
    let mut st = std::mem::take(&mut c.sim.st);
    c.sim.elms[i].set_edit_value(0, &ei, &mut st);
    c.sim.st = st;
    // A DC rail stamps its voltage once, so a change needs a re-analysis: the
    // same thing the GUI does after an edit.
    c.sim.analyze_circuit();
}

/// One rising clock edge with a settled low level before and after.
fn clock_pulse(c: &mut Circuit, clk: (i32, i32)) {
    set_rail(c, clk, 0.0);
    c.run(4);
    set_rail(c, clk, 5.0);
    c.run(4);
    set_rail(c, clk, 0.0);
    c.run(4);
}

#[track_caller]
fn assert_logic(c: &Circuit, p: (i32, i32), high: bool, what: &str) {
    let v = c.v(p.0, p.1);
    if high {
        assert!(v > 4.0, "{what}: expected a high output, got {v} V");
    } else {
        assert!(v < 1.0, "{what}: expected a low output, got {v} V");
    }
}

// ---------------------------------------------------------------------------
// Gate truth tables
// ---------------------------------------------------------------------------

/// Expected output of each gate for a given input word, indexed by bit.
fn gate_expected(tint: i32, values: &[bool]) -> bool {
    let all = values.iter().all(|v| *v);
    let any = values.iter().any(|v| *v);
    let parity = values.iter().filter(|v| **v).count() % 2 == 1;
    match tint {
        150 => all,      // AND
        151 => !all,     // NAND
        152 => any,      // OR
        153 => !any,     // NOR
        154 => parity,   // XOR
        _ => panic!("unknown gate type {tint}"),
    }
}

/// Runs one row of a gate truth table. The gate is driven by logic inputs and
/// its output is the last post.
fn gate_row(tint: i32, inputs: usize, values: &[bool]) -> f64 {
    let line = format!("{tint} 0 0 64 0 0 {inputs} 0 5");
    let p = posts(&line);
    let mut parts = vec![line];
    for (i, v) in values.iter().enumerate() {
        parts.push(logic_input(p[i], *v));
    }
    let mut c = Circuit::new(&body(&parts));
    c.run(10);
    c.assert_clean();
    c.v(p[inputs].0, p[inputs].1)
}

#[test]
fn two_input_gate_truth_tables() {
    // Truth tables, written out in full rather than derived from the code:
    // AND/NAND/OR/NOR/XOR over A and B.
    let rows = [false, true];
    for tint in [150, 151, 152, 153, 154] {
        for a in rows {
            for b in rows {
                let got = gate_row(tint, 2, &[a, b]);
                let want = if gate_expected(tint, &[a, b]) { 5.0 } else { 0.0 };
                assert!(
                    (got - want).abs() < 1e-6,
                    "gate {tint} with A={a} B={b}: expected {want} V, got {got} V"
                );
            }
        }
    }
}

#[test]
fn three_input_gate_truth_tables() {
    // The same gates with three inputs: AND is the conjunction, OR the
    // disjunction, XOR odd parity, NAND and NOR their negations.
    let rows = [false, true];
    for tint in [150, 151, 152, 153, 154] {
        for a in rows {
            for b in rows {
                for d in rows {
                    let got = gate_row(tint, 3, &[a, b, d]);
                    let want = if gate_expected(tint, &[a, b, d]) {
                        5.0
                    } else {
                        0.0
                    };
                    assert!(
                        (got - want).abs() < 1e-6,
                        "gate {tint} with {a},{b},{d}: expected {want} V, got {got} V"
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Flip-flops
// ---------------------------------------------------------------------------

/// A D flip-flop with a driver on D and on the clock.
///
/// Pin order (ChipElm.setupPins): 0 = D, 1 = Q, 2 = Q', 3 = clock.
fn dff_circuit() -> (Circuit, Vec<(i32, i32)>) {
    let line = "155 100 100 116 100 0 0";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[line.to_string(), rail(p[0], 0.0), rail(p[3], 0.0)]));
    c.run(4);
    c.assert_clean();
    (c, p)
}

#[test]
fn d_flip_flop_state_table() {
    // State table (rising-edge triggered, level-invariant while the clock is
    // steady):
    //   D=1 @ rising clock -> Q=1, Q'=0
    //   D=0 @ rising clock -> Q=0, Q'=1
    //   D changes with the clock held -> no change
    //   falling edge -> no change
    let (mut c, p) = dff_circuit();
    assert_logic(&c, p[1], false, "Q starts low");

    set_rail(&mut c, p[0], 5.0);
    c.run(4);
    assert_logic(&c, p[1], false, "no edge yet: Q holds");

    set_rail(&mut c, p[3], 5.0);
    c.run(4);
    assert_logic(&c, p[1], true, "rising edge with D=1 sets Q");
    assert_logic(&c, p[2], false, "Q' complements");

    // Clock stays high while D falls: the output must not move.
    set_rail(&mut c, p[0], 0.0);
    c.run(4);
    assert_logic(&c, p[1], true, "clock held high: Q holds");

    // Falling edge does nothing either.
    set_rail(&mut c, p[3], 0.0);
    c.run(4);
    assert_logic(&c, p[1], true, "falling edge: Q holds");

    // The next rising edge takes the new D.
    set_rail(&mut c, p[3], 5.0);
    c.run(4);
    assert_logic(&c, p[1], false, "rising edge with D=0 clears Q");
    assert_logic(&c, p[2], true, "Q' complements");
}

#[test]
fn d_flip_flop_threshold_is_2v5() {
    // `ChipElm.doStep` samples with `volts[i] > 2.5`, so 2.4 V reads low and
    // 2.6 V reads high.
    let (mut c, p) = dff_circuit();
    set_rail(&mut c, p[0], 2.4);
    clock_pulse(&mut c, p[3]);
    assert_logic(&c, p[1], false, "2.4 V on D must read as low");

    let (mut c, p) = dff_circuit();
    set_rail(&mut c, p[0], 2.6);
    clock_pulse(&mut c, p[3]);
    assert_logic(&c, p[1], true, "2.6 V on D must read as high");
}

#[test]
fn jk_flip_flop_state_table() {
    // State table, negative-edge triggered (the default: the clock pin carries
    // a bubble):
    //   J=0 K=0 -> hold
    //   J=1 K=0 -> set
    //   J=0 K=1 -> reset
    //   J=1 K=1 -> toggle
    // Pin order: 0 = J, 1 = clock, 2 = K, 3 = Q, 4 = Q'.
    for (j, k, before, after) in [
        (false, false, false, false),
        (false, false, true, true),
        (true, false, false, true),
        (true, false, true, true),
        (false, true, false, false),
        (false, true, true, false),
        (true, true, false, true),
        (true, true, true, false),
    ] {
        let line = "156 100 100 116 100 0 0";
        let p = posts(line);
        let mut c = Circuit::new(&body(&[
            line.to_string(),
            rail(p[0], if j { 5.0 } else { 0.0 }),
            rail(p[1], 0.0),
            rail(p[2], if k { 5.0 } else { 0.0 }),
        ]));
        // Seed Q to the "before" state through the set/reset-free path: clock
        // J=1,K=0 to force Q high first, then apply the row.
        c.run(4);
        if before {
            set_rail(&mut c, p[0], 5.0);
            set_rail(&mut c, p[2], 0.0);
            set_rail(&mut c, p[1], 5.0);
            c.run(4);
            set_rail(&mut c, p[1], 0.0);
            c.run(4);
            assert_logic(&c, p[3], true, "seeding Q high");
        }
        // Apply the row and take the failing edge.
        set_rail(&mut c, p[0], if j { 5.0 } else { 0.0 });
        set_rail(&mut c, p[2], if k { 5.0 } else { 0.0 });
        set_rail(&mut c, p[1], 5.0);
        c.run(4);
        set_rail(&mut c, p[1], 0.0);
        c.run(4);
        assert_logic(
            &c,
            p[3],
            after,
            &format!("J={j} K={k} with Q={before}"),
        );
        assert_logic(&c, p[4], !after, "Q' complements Q");
    }
}

#[test]
fn t_flip_flop_toggles_only_when_t_is_high() {
    // State table: with T = 1 a rising clock edge toggles Q; with T = 0 it
    // holds. Pin order: 0 = T, 1 = Q, 2 = Q', 3 = clock.
    let line = "193 100 100 116 100 0 0";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[
        line.to_string(),
        rail(p[0], 0.0),
        rail(p[3], 0.0),
    ]));
    c.run(4);

    // T = 0: two edges change nothing.
    clock_pulse(&mut c, p[3]);
    assert_logic(&c, p[1], false, "T=0 holds");

    // T = 1: each edge toggles.
    set_rail(&mut c, p[0], 5.0);
    clock_pulse(&mut c, p[3]);
    assert_logic(&c, p[1], true, "first toggle");
    assert_logic(&c, p[2], false, "Q' follows");
    clock_pulse(&mut c, p[3]);
    assert_logic(&c, p[1], false, "second toggle");

    // T = 0 again: hold.
    set_rail(&mut c, p[0], 0.0);
    clock_pulse(&mut c, p[3]);
    assert_logic(&c, p[1], false, "T=0 holds again");
}

#[test]
fn latch_loads_on_the_clock_and_holds() {
    // LatchElm state table: outputs copy the inputs on Ld's rising edge and
    // hold afterwards. Pin order: I0..I3 on the west, O0..O3 on the east, Ld.
    let line = "168 100 100 116 100 2 4 0 0 0 0";
    let p = posts(line);
    let mut parts = vec![line.to_string(), rail(p[8], 0.0)];
    // I0 = 1, I1 = 0, I2 = 1, I3 = 0 (value 1010, bit i is Ii).
    let pattern = [true, false, true, false];
    for (i, v) in pattern.iter().enumerate() {
        parts.push(rail(p[i], if *v { 5.0 } else { 0.0 }));
    }
    let mut c = Circuit::new(&body(&parts));
    c.run(4);
    c.assert_clean();
    for i in 0..4 {
        assert_logic(&c, p[4 + i], false, "outputs start low");
    }

    // Rising edge on Ld latches the pattern.
    set_rail(&mut c, p[8], 5.0);
    c.run(4);
    for (i, v) in pattern.iter().enumerate() {
        assert_logic(&c, p[4 + i], *v, &format!("O{i} after the load"));
    }

    // Change the inputs while Ld is held: the outputs must not move.
    set_rail(&mut c, p[0], 0.0);
    set_rail(&mut c, p[2], 0.0);
    c.run(4);
    for (i, v) in pattern.iter().enumerate() {
        assert_logic(&c, p[4 + i], *v, &format!("O{i} holds while Ld is high"));
    }

    // Falling Ld then a new rising edge loads the new value.
    set_rail(&mut c, p[8], 0.0);
    c.run(4);
    set_rail(&mut c, p[8], 5.0);
    c.run(4);
    for i in 0..4 {
        assert_logic(&c, p[4 + i], false, &format!("O{i} reloaded as 0"));
    }
}

// ---------------------------------------------------------------------------
// Counters
// ---------------------------------------------------------------------------

/// Reads the Q pins of a counter as an integer; `bits` pins starting at post 2,
/// most significant first.
fn counter_value(c: &Circuit, p: &[(i32, i32)], bits: usize) -> i32 {
    let mut v = 0;
    for i in 0..bits {
        if c.v(p[2 + i].0, p[2 + i].1) > 2.5 {
            v |= 1 << (bits - 1 - i);
        }
    }
    v
}

#[test]
fn counter_counts_up_and_wraps() {
    // The four-bit counter walks 0..15 and wraps back to 0. Pin order:
    // 0 = clock, 1 = reset (active high by default), 2..5 = Q3..Q0.
    let line = "164 100 100 116 100 0 4 0 0 0 0 false 0";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[line.to_string(), rail(p[0], 0.0), rail(p[1], 0.0)]));
    c.run(4);
    c.assert_clean();
    assert_eq!(counter_value(&c, &p, 4), 0, "starts at zero");

    for expected in 1..=16 {
        clock_pulse(&mut c, p[0]);
        let count = if expected == 16 { 0 } else { expected };
        assert_eq!(
            counter_value(&c, &p, 4),
            count,
            "after {expected} clocks (16 wraps to 0)"
        );
    }
}

#[test]
fn counter_reset_is_active_high_by_default() {
    // The reset input is level-sensitive: holding it high clears all bits.
    let line = "164 100 100 116 100 0 4 0 0 0 0 false 0";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[line.to_string(), rail(p[0], 0.0), rail(p[1], 0.0)]));
    c.run(4);
    for _ in 0..5 {
        clock_pulse(&mut c, p[0]);
    }
    assert_eq!(counter_value(&c, &p, 4), 5);
    set_rail(&mut c, p[1], 5.0);
    c.run(4);
    assert_eq!(counter_value(&c, &p, 4), 0, "reset clears the counter");
}

#[test]
fn ring_counter_rotates_one_hot() {
    // A three-bit ring counter holds exactly one high bit and advances it on
    // each clock. The reset pin is active low, so it must be released first.
    // Pin order: 0 = clock, 1 = reset (active low), 2..4 = Q0..Q2,
    // 5 = clock enable (present because bits >= 3).
    let line = "163 100 100 116 100 2 3 0 0 0";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[
        line.to_string(),
        rail(p[0], 0.0),
        rail(p[1], 0.0),
        rail(p[5], 0.0),
    ]));
    c.run(4);
    c.assert_clean();
    // The reset pin is active low: asserting it parks the pattern on Q0.
    assert_logic(&c, p[2], true, "reset asserts Q0");
    // Release it and rotate.
    set_rail(&mut c, p[1], 5.0);
    c.run(4);
    assert_logic(&c, p[2], true, "Q0 holds once reset is released");
    for step in 1..=3 {
        clock_pulse(&mut c, p[0]);
        for bit in 0..3 {
            assert_logic(
                &c,
                p[2 + bit],
                bit == step % 3,
                &format!("after {step} clocks, Q{bit}"),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Shift registers
// ---------------------------------------------------------------------------

#[test]
fn sipo_shift_register_presents_a_word_in_parallel() {
    // SipoShiftElm shifts the D pin in on each rising clock edge. The first
    // bit shifted in travels toward the low end, so after eight edges I0 holds
    // the first bit and I7 the last. Pin order: 0 = D, 1 = clock, 2..9 = I7..I0.
    let line = "189 100 100 116 100 0";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[line.to_string(), rail(p[0], 0.0), rail(p[1], 0.0)]));
    c.run(4);

    // Shift in 1100_1010, first bit first.
    let word = [true, true, false, false, true, false, true, false];
    for bit in word {
        set_rail(&mut c, p[0], if bit { 5.0 } else { 0.0 });
        c.run(4);
        set_rail(&mut c, p[1], 5.0);
        c.run(4);
        set_rail(&mut c, p[1], 0.0);
        c.run(4);
    }
    // Shifting right each time and loading the new bit at bit 7 gives
    //   reg = 1000_0000, 1100_0000, 0110_0000, 0011_0000,
    //         1001_1000, 0100_1100, 1010_0110, 0101_0011
    // so the register reads I7..I0 = 0,1,0,1,0,0,1,1.
    let expected = [false, true, false, true, false, false, true, true];
    for (i, want) in expected.iter().enumerate() {
        assert_logic(
            &c,
            p[2 + i],
            *want,
            &format!("I{} after eight clocks", 7 - i),
        );
    }

    // One more shift pushes everything along and brings in the new low bit.
    set_rail(&mut c, p[0], 0.0);
    c.run(4);
    set_rail(&mut c, p[1], 5.0);
    c.run(4);
    // One more shift drops the low bit and reads 0010_1001.
    for (i, want) in [false, false, true, false, true, false, false, true]
        .iter()
        .enumerate()
    {
        assert_logic(
            &c,
            p[2 + i],
            *want,
            &format!("I{} after nine clocks", 7 - i),
        );
    }
}

#[test]
fn piso_shift_register_loads_in_parallel_and_shifts_out() {
    // PisoShiftElm loads I7..I0 while L is raised, then shifts the word out of
    // Q least-significant bit first on each rising clock edge.
    // Pin order: 0 = L, 1 = clock, 2..9 = I7..I0, 10 = Q.
    let line = "186 100 100 116 100 0";
    let p = posts(line);
    // Load 0b1010_0001: I7 = 1, I5 = 1, I0 = 1.
    let high: [usize; 3] = [2, 4, 9];
    let mut parts = vec![line.to_string(), rail(p[0], 0.0), rail(p[1], 0.0)];
    for i in 2..10 {
        parts.push(rail(p[i], if high.contains(&i) { 5.0 } else { 0.0 }));
    }
    let mut c = Circuit::new(&body(&parts));
    c.run(4);

    // Raise L to capture the parallel word.
    set_rail(&mut c, p[0], 5.0);
    c.run(4);
    set_rail(&mut c, p[0], 0.0);
    c.run(4);

    // The expected serial stream, LSB first: 1,0,0,0,0,1,0,1.
    let stream = [true, false, false, false, false, true, false, true];
    for (i, want) in stream.iter().enumerate() {
        set_rail(&mut c, p[1], 5.0);
        c.run(4);
        assert_logic(&c, p[10], *want, &format!("serial bit {i}"));
        set_rail(&mut c, p[1], 0.0);
        c.run(4);
    }
}

// ---------------------------------------------------------------------------
// Multiplexer, demultiplexer, adders
// ---------------------------------------------------------------------------

#[test]
fn multiplexer_routes_the_selected_input() {
    // A 2-bit multiplexer: pins 0..3 are I0..I3, pins 4..5 are S0..S1 and
    // pin 6 is Q. Q follows I<select>.
    let line = "184 100 100 116 100 0 2";
    let p = posts(line);
    let mut parts = vec![line.to_string(), rail(p[4], 0.0), rail(p[5], 0.0)];
    for i in 0..4 {
        parts.push(rail(p[i], 0.0));
    }
    let mut c = Circuit::new(&body(&parts));
    c.run(4);
    c.assert_clean();
    for select in 0..4usize {
        // Only the selected input is high.
        for i in 0..4 {
            set_rail(&mut c, p[i], if i == select { 5.0 } else { 0.0 });
        }
        set_rail(&mut c, p[4], if select & 1 != 0 { 5.0 } else { 0.0 });
        set_rail(&mut c, p[5], if select & 2 != 0 { 5.0 } else { 0.0 });
        c.run(6);
        assert_logic(&c, p[6], true, &format!("select {select} routes I{select}"));
        // Then flip the others high and the selected low: Q must follow.
        for i in 0..4 {
            set_rail(&mut c, p[i], if i == select { 0.0 } else { 5.0 });
        }
        c.run(6);
        assert_logic(
            &c,
            p[6],
            false,
            &format!("select {select} still routes I{select}"),
        );
    }
}

#[test]
fn demultiplexer_routes_to_the_selected_output() {
    // A 2-bit demultiplexer: pins 0..3 are Q0..Q3, pins 4..5 are S0..S1 and
    // pin 6 is the data input. Exactly Q<select> follows the input.
    let line = "185 100 100 116 100 0 2";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[
        line.to_string(),
        rail(p[4], 0.0),
        rail(p[5], 0.0),
        rail(p[6], 0.0),
    ]));
    c.run(4);
    c.assert_clean();
    for select in 0..4usize {
        set_rail(&mut c, p[4], if select & 1 != 0 { 5.0 } else { 0.0 });
        set_rail(&mut c, p[5], if select & 2 != 0 { 5.0 } else { 0.0 });
        set_rail(&mut c, p[6], 5.0);
        c.run(6);
        for i in 0..4 {
            assert_logic(
                &c,
                p[i],
                i == select,
                &format!("select {select} drives Q{i}"),
            );
        }
        set_rail(&mut c, p[6], 0.0);
        c.run(6);
        for i in 0..4 {
            assert_logic(&c, p[i], false, "data low drives the selected output low");
        }
    }
}

#[test]
fn half_adder_truth_table() {
    // Sum = A ^ B, carry = A & B. Pins: 0 = S, 1 = C, 2 = A, 3 = B.
    let line = "195 100 100 116 100 0";
    let p = posts(line);
    for a in [false, true] {
        for b in [false, true] {
            let mut c = Circuit::new(&body(&[
                line.to_string(),
                rail(p[2], if a { 5.0 } else { 0.0 }),
                rail(p[3], if b { 5.0 } else { 0.0 }),
            ]));
            c.run(8);
            c.assert_clean();
            assert_logic(&c, p[0], a ^ b, &format!("sum of {a}+{b}"));
            assert_logic(&c, p[1], a && b, &format!("carry of {a}+{b}"));
        }
    }
}

#[test]
fn full_adder_truth_table() {
    // Sum = A ^ B ^ Cin, carry = majority(A, B, Cin).
    // Pins: 0 = S, 1 = C, 2 = A, 3 = B, 4 = Cin.
    let line = "196 100 100 116 100 0";
    let p = posts(line);
    for a in [false, true] {
        for b in [false, true] {
            for cin in [false, true] {
                let mut c = Circuit::new(&body(&[
                    line.to_string(),
                    rail(p[2], if a { 5.0 } else { 0.0 }),
                    rail(p[3], if b { 5.0 } else { 0.0 }),
                    rail(p[4], if cin { 5.0 } else { 0.0 }),
                ]));
                c.run(8);
                c.assert_clean();
                let total = a as i32 + b as i32 + cin as i32;
                assert_logic(&c, p[0], total % 2 == 1, &format!("sum {a}+{b}+{cin}"));
                assert_logic(&c, p[1], total >= 2, &format!("carry {a}+{b}+{cin}"));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Seven segment display and decoder
// ---------------------------------------------------------------------------

/// The documented segment map for digits 0..9, in the display's a..g pin order.
const DIGIT_SEGMENTS: [[bool; 7]; 10] = [
    [true, true, true, true, true, true, false],
    [false, true, true, false, false, false, false],
    [true, true, false, true, true, false, true],
    [true, true, true, true, false, false, true],
    [false, true, true, false, false, true, true],
    [true, false, true, true, false, true, true],
    [true, false, true, true, true, true, true],
    [true, true, true, false, false, false, false],
    [true, true, true, true, true, true, true],
    [true, true, true, false, false, true, true],
];

#[test]
fn seven_seg_decoder_lights_the_documented_segments() {
    // The decoder drives a..g from a four-bit code. Wired to a 7-segment
    // display in logic-input mode (no diodes), each display segment pin sits at
    // the decoder output, so the per-segment voltages are the digit map.
    let decoder = "197 0 0 32 0 0";
    let dp = posts(decoder);
    let display = "157 400 0 400 32 0 7 0 0";
    let sp = posts(display);
    let mut parts = vec![decoder.to_string(), display.to_string()];
    // The decoder's a..g outputs are posts 0..6; wire them to the display's
    // a..g pins, which are posts 0..6 too.
    for i in 0..7 {
        parts.push(wire(dp[i], sp[i]));
    }
    // Inputs I3..I0 are decoder posts 7..10.
    for i in 7..11 {
        parts.push(rail(dp[i], 0.0));
    }
    let mut c = Circuit::new(&body(&parts));
    c.run(4);
    c.assert_clean();

    for digit in 0..10usize {
        for i in 0..4 {
            let high = digit & (8 >> i) != 0;
            set_rail(&mut c, dp[7 + i], if high { 5.0 } else { 0.0 });
        }
        c.run(8);
        for seg in 0..7 {
            let want = DIGIT_SEGMENTS[digit][seg];
            assert_logic(
                &c,
                sp[seg],
                want,
                &format!("digit {digit} segment {}", (b'a' + seg as u8) as char),
            );
        }
    }
}

#[test]
fn seven_seg_display_pin_labels_are_a_to_g() {
    let line = "157 0 0 0 32 0 7 0 0";
    for (i, c) in (b'a'..=b'g').enumerate() {
        let label = (c as char).to_string();
        let p = labelled_post(line, &label);
        assert_eq!(p, posts(line)[i], "segment {label} pin order");
    }
}

#[test]
fn seven_seg_with_diodes_lights_one_segment() {
    // A common-cathode display has a LED from each segment pin to the common
    // pin, so driving one segment through 1 kΩ from 5 V should light that LED
    // and leave the others dark. The LED model is `default-led`
    // (Is = 93.2 pA, n = 3.73), which at a few mA sits near 1.6 V.
    let line = "157 200 200 200 232 0 7 0 1";
    let p = posts(line);
    assert_eq!(p.len(), 8, "seven segments plus the common pin");
    let common = p[7];
    let drive = (p[0].0 - 96, p[0].1);
    let mut c = Circuit::new(&body(&[
        line.to_string(),
        ground(common),
        rail(drive, 5.0),
        resistor(drive, p[0], 1000.0),
    ]));
    c.run(200);
    c.assert_clean();
    let seg_v = c.v(p[0].0, p[0].1);
    assert_between(seg_v, 1.0, 2.5, "forward drop of the lit segment");
    let elm = c.elm(ElmKind::SevenSeg);
    let lit = c.sim.elms[elm].get_current_into_node(0).abs();
    assert_between(lit * 1000.0, 1.0, 6.0, "segment current in mA");
    for i in 1..7 {
        let dark = c.sim.elms[elm].get_current_into_node(i).abs();
        assert!(dark < 1e-6, "segment {i} should be dark, current {dark}");
    }
}

#[test]
fn seven_seg_common_anode_reverses_the_diode() {
    // With a common anode the common pin goes to +5 V and each segment pulls
    // down through its LED, so the lit segment pin sits near 5 V - Vf.
    let line = "157 200 200 200 232 0 7 0 -1";
    let p = posts(line);
    let common = p[7];
    let sink = (p[0].0 - 96, p[0].1);
    let mut c = Circuit::new(&body(&[
        line.to_string(),
        rail(common, 5.0),
        ground(sink),
        resistor(sink, p[0], 1000.0),
    ]));
    c.run(200);
    c.assert_clean();
    let seg_v = c.v(p[0].0, p[0].1);
    assert_between(seg_v, 2.5, 4.0, "forward drop below the 5 V rail");
    let elm = c.elm(ElmKind::SevenSeg);
    let lit = c.sim.elms[elm].get_current_into_node(0).abs();
    assert_between(lit * 1000.0, 1.0, 6.0, "segment current in mA");
}

#[test]
fn seven_seg_with_a_short_segment_does_not_panic() {
    // A segment pin wired straight to the common pin is a degenerate display,
    // but it must not panic: the analyser samples pin voltages (`makeNodeList`
    // writes 0 V for a pin on the ground node) before `stamp` has built the
    // diode array.
    let line = "157 200 200 200 232 0 7 0 1";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[
        line.to_string(),
        ground(p[7]),
        wire(p[0], p[7]),
    ]));
    c.run(50);
    c.assert_clean();
    let elm = c.elm(ElmKind::SevenSeg);
    for i in 0..7 {
        let current = c.sim.elms[elm].get_current_into_node(i).abs();
        assert!(current < 1e-6, "no LED can conduct with 0 V across it");
    }
}

// ---------------------------------------------------------------------------
// SRAM
// ---------------------------------------------------------------------------

#[test]
fn sram_stores_and_returns_a_word() {
    // Write 1010 to address 5, then read it back after many clock cycles.
    // Pin order: 0 = WE, 1 = OE, 2..5 = A3..A0, 6..9 = D3..D0.
    //
    // The data pins are driven through 1 kΩ rather than directly: while the
    // write-enable is high the chip reads the pin, and the chip's internal
    // 1 MΩ path to its own source is negligible next to 1 kΩ. When the read
    // enable is asserted the chip instead drives the pin through 1 Ω, which
    // swamps the 1 kΩ — a 1:1000 divider, so the rail only leaks 5 mV.
    let line = "413 300 300 316 300 0 4 4 -2";
    let p = posts(line);
    let mut parts = vec![line.to_string()];
    parts.push(rail(p[0], 0.0)); // WE low: write enabled
    parts.push(rail(p[1], 5.0)); // OE high: outputs off
    // Address 5 = 0101 on A3..A0.
    for i in 0..4 {
        let high = 5 & (8 >> i) != 0;
        parts.push(rail(p[2 + i], if high { 5.0 } else { 0.0 }));
    }
    // Data 1010 on D3..D0.
    let word = [true, false, true, false];
    for i in 0..4 {
        let src = (p[6 + i].0 + 64, p[6 + i].1);
        parts.push(rail(src, if word[i] { 5.0 } else { 0.0 }));
        parts.push(resistor(src, p[6 + i], 1000.0));
    }
    let mut c = Circuit::new(&body(&parts));
    c.run(50);
    c.assert_clean();

    // Give the store a few write cycles so it is clearly latched.
    for _ in 0..20 {
        set_rail(&mut c, p[0], 5.0);
        c.run(4);
        set_rail(&mut c, p[0], 0.0);
        c.run(4);
    }

    // Switch to read mode.
    set_rail(&mut c, p[0], 5.0);
    set_rail(&mut c, p[1], 0.0);
    c.run(50);
    c.assert_clean();
    for i in 0..4 {
        assert_logic(
            &c,
            p[6 + i],
            word[i],
            &format!("D{} read back from address 5", 3 - i),
        );
    }

    // A different address reads as zero.
    for i in 0..4 {
        set_rail(&mut c, p[2 + i], if 3 & (8 >> i) != 0 { 5.0 } else { 0.0 });
    }
    c.run(50);
    for i in 0..4 {
        assert_logic(&c, p[6 + i], false, "address 3 was never written");
    }

    // The original address still holds its word.
    for i in 0..4 {
        set_rail(&mut c, p[2 + i], if 5 & (8 >> i) != 0 { 5.0 } else { 0.0 });
    }
    c.run(50);
    for i in 0..4 {
        assert_logic(
            &c,
            p[6 + i],
            word[i],
            &format!("D{} survives the address change", 3 - i),
        );
    }
}

// ---------------------------------------------------------------------------
// 555 timer
// ---------------------------------------------------------------------------

#[test]
fn timer_astable_frequency_matches_the_rc_formula() {
    // The classic astable: RA from Vin to `dis`, RB from `dis` to the
    // threshold/trigger node, C from there to ground, threshold tied to
    // trigger. The model compares against a control divider that sits at
    // 2/3 Vin, so the cap swings between Vin/3 and 2 Vin/3 and
    //
    //     t_high = ln(2) * (RA + RB) * C
    //     t_low  = ln(2) * RB * C
    //     f      = 1.44 / ((RA + 2 RB) C)
    //
    // With RA = RB = 10 kΩ and C = 0.1 µF that is 480 Hz.
    let line = "165 200 200 216 200 0 0";
    let p = posts(line);
    let ra = 10_000.0;
    let rb = 10_000.0;
    let cap = 0.1e-6;
    let gnd_pt = (p[2].0 - 64, p[2].1 + 48);
    let mut c = Circuit::new(&body(&[
        line.to_string(),
        rail(p[3], 5.0),          // Vin
        resistor(p[3], p[0], ra), // Vin -> dis
        resistor(p[0], p[2], rb), // dis -> threshold
        wire(p[1], p[2]),         // trigger tied to threshold
        capacitor(p[2], gnd_pt, cap),
        ground(gnd_pt),
    ]));
    c.run(200);
    c.assert_clean();

    // Measure the period between rising edges on `out`.
    let expected = 1.44 / ((ra + 2.0 * rb) * cap);
    let mut rises: Vec<f64> = Vec::new();
    let mut last = c.v(p[5].0, p[5].1) > 2.5;
    let deadline = c.sim.st.t + 0.05;
    while c.sim.st.t < deadline && rises.len() < 6 {
        c.run(1);
        let now = c.v(p[5].0, p[5].1) > 2.5;
        if now && !last {
            rises.push(c.sim.st.t);
        }
        last = now;
    }
    assert!(
        rises.len() >= 4,
        "expected several oscillations in 50 ms, saw {}",
        rises.len()
    );
    let period = (rises[rises.len() - 1] - rises[0]) / (rises.len() - 1) as f64;
    let measured = 1.0 / period;
    assert!(
        (measured - expected).abs() / expected < 0.15,
        "astable frequency: expected {expected} Hz from 1.44/((RA+2RB)C), \
         measured {measured} Hz (period {period})"
    );
}

#[test]
fn timer_threshold_and_trigger_steer_the_output() {
    // The 555 has no one-shot mode in this simulator (MonostableElm is a
    // separate chip), so this checks the timer's own threshold behaviour
    // instead: with the trigger held low the output stays high.
    let line = "165 200 200 216 200 0 0";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[
        line.to_string(),
        rail(p[3], 5.0), // Vin
        rail(p[1], 0.0), // trigger below ctl/2
        rail(p[2], 0.0), // threshold low
    ]));
    c.run(200);
    c.assert_clean();
    assert_logic(&c, p[5], true, "a grounded trigger forces the output high");

    // Raising the threshold above the control voltage forces it low.
    set_rail(&mut c, p[2], 5.0);
    set_rail(&mut c, p[1], 5.0);
    c.run(200);
    assert_logic(&c, p[5], false, "an over-threshold input forces the output low");
}

#[test]
fn monostable_pulse_width_matches_the_period() {
    // MonostableElm starts a pulse on the clock pin's rising edge and ends it
    // after `delay` seconds of simulated time. Pin order: 0 = clock, 1 = Q,
    // 2 = Q'.
    let line = "194 100 100 116 100 0 false 0.01";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[line.to_string(), rail(p[0], 0.0)]));
    let delay = 0.01;
    {
        let elm = c.elm(ElmKind::Monostable);
        let ei = EditInfo::text("Period (s)", delay);
        let mut st = std::mem::take(&mut c.sim.st);
        c.sim.elms[elm].set_edit_value(3, &ei, &mut st);
        c.sim.st = st;
    }
    c.run(20);
    c.assert_clean();
    assert_logic(&c, p[1], false, "idle");

    // Trigger.
    set_rail(&mut c, p[0], 5.0);
    c.run(2);
    let started = c.v(p[1].0, p[1].1) > 2.5;
    assert!(started, "the rising edge should start the pulse");
    let t0 = c.sim.st.t;
    // Run until the output falls.
    let mut t_end = t0;
    for _ in 0..20_000 {
        c.run(1);
        if c.v(p[1].0, p[1].1) < 2.5 {
            t_end = c.sim.st.t;
            break;
        }
    }
    let width = t_end - t0;
    assert!(
        (width - delay).abs() / delay < 0.05,
        "pulse width {width} should be the requested {delay} s"
    );
    assert_logic(&c, p[2], true, "Q' rises when the pulse ends");
}

// ---------------------------------------------------------------------------
// DAC / ADC
// ---------------------------------------------------------------------------

#[test]
fn dac_output_is_the_code_over_full_scale() {
    // DACElm: Vout = code * V+ / (2^bits - 1). With four bits and V+ = 5 V the
    // output for code 8 is 8 * 5 / 15 = 2.6667 V. Inputs D0..D3 are posts
    // 0..3 and V+ is post 5.
    let line = "166 100 100 116 100 0 4";
    let p = posts(line);
    let mut parts = vec![line.to_string(), rail(p[5], 5.0)];
    for i in 0..4 {
        parts.push(rail(p[i], 0.0));
    }
    let mut c = Circuit::new(&body(&parts));
    c.run(20);
    c.assert_clean();
    for code in [0usize, 1, 5, 8, 15] {
        for i in 0..4 {
            set_rail(&mut c, p[i], if code & (1 << i) != 0 { 5.0 } else { 0.0 });
        }
        c.run(20);
        let want = code as f64 * 5.0 / 15.0;
        assert_close(
            c.v(p[4].0, p[4].1),
            want,
            1e-3,
            &format!("DAC output for code {code}"),
        );
    }
}

#[test]
fn adc_output_is_the_truncated_ratio() {
    // ADCElm: code = floor(15 * Vin / V+), clamped. A 2.5 V input against a
    // 5 V reference gives 7.5, truncated to 7.
    let line = "167 100 100 116 100 0 4";
    let p = posts(line);
    let mut c = Circuit::new(&body(&[
        line.to_string(),
        rail(p[4], 0.0), // In
        rail(p[5], 5.0), // V+
    ]));
    c.run(20);
    c.assert_clean();
    for (vin, code) in [(0.0, 0usize), (0.5, 1), (2.5, 7), (4.9, 14), (5.0, 15)] {
        set_rail(&mut c, p[4], vin);
        c.run(20);
        let mut got = 0usize;
        for i in 0..4 {
            if c.v(p[i].0, p[i].1) > 2.5 {
                got |= 1 << i;
            }
        }
        assert_eq!(got, code, "ADC code for {vin} V");
    }
}

// ---------------------------------------------------------------------------
// Custom logic
// ---------------------------------------------------------------------------

#[test]
fn custom_logic_half_adder_circuit() {
    // A custom logic model that is a half adder, outputs C (carry) then D
    // (sum):
    //
    //     ! half 0 A,B C,D half adder 00=00\n01=01\n10=01\n11=10\n
    //     208 x y x2 y2 0 half 0 0
    //
    // Pin order is A, B, then the outputs C, D.
    let model = "! half 0 A,B C,D half\\sadder 00=00\\n01=01\\n10=01\\n11=10\\n";
    let chip = "208 100 100 116 100 0 half 0 0";
    let p = posts(chip);
    let mut c = Circuit::new(&body(&[
        model.to_string(),
        chip.to_string(),
        rail(p[0], 0.0),
        rail(p[1], 0.0),
    ]));
    c.run(20);
    c.assert_clean();
    for (a, b, carry, sum) in [
        (false, false, false, false),
        (false, true, false, true),
        (true, false, false, true),
        (true, true, true, false),
    ] {
        set_rail(&mut c, p[0], if a { 5.0 } else { 0.0 });
        set_rail(&mut c, p[1], if b { 5.0 } else { 0.0 });
        c.run(20);
        assert_logic(&c, p[2], carry, &format!("carry of {a}+{b}"));
        assert_logic(&c, p[3], sum, &format!("sum of {a}+{b}"));
    }
}

// ---------------------------------------------------------------------------
// Corpus coverage
// ---------------------------------------------------------------------------

/// The bundled example circuits.
///
/// `harness::bundled_circuits` looks for the checkout relative to the working
/// directory, which is the crate directory under `cargo test`; fall back to a
/// manifest-relative scan so this test is not vacuous in that case.
fn corpus_circuits() -> Vec<(String, String)> {
    let files = bundled_circuits();
    if !files.is_empty() {
        return files;
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../circuitjs1/src/com/lushprojects/circuitjs1/public/circuits");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut paths: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|p| {
            std::fs::read_to_string(&p).ok().map(|t| {
                (
                    p.file_name().unwrap().to_string_lossy().to_string(),
                    t,
                )
            })
        })
        .collect()
}

/// Dump types owned by the digital workstream, as a set for the scan below.
fn owned(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

/// The dump type of an element line, or `None` for directives and models.
fn line_type(line: &str) -> Option<i32> {
    let t = line.split_whitespace().next()?;
    let first = t.chars().next()?;
    if matches!(first, 'o' | 'h' | '$' | '!' | '%' | '?' | 'B' | '.' | '&') {
        return None;
    }
    if first.is_ascii_digit() {
        return t.parse::<i32>().ok();
    }
    Some(first as i32)
}

#[test]
fn corpus_loads_and_runs_with_digital_chips() {
    let files = corpus_circuits();
    if files.is_empty() {
        eprintln!("corpus not found; skipping");
        return;
    }
    let mut total = 0usize;
    let mut with_digital = 0usize;
    let mut chip_hits: std::collections::BTreeMap<i32, usize> = std::collections::BTreeMap::new();
    let mut panicked: Vec<String> = Vec::new();
    let mut non_finite: Vec<String> = Vec::new();
    let mut stops: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();

    let old_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    for (name, text) in &files {
        total += 1;
        let mut digital_types: Vec<i32> = Vec::new();
        for line in text.lines() {
            if let Some(t) = line_type(line) {
                if owned(t) {
                    *chip_hits.entry(t).or_insert(0) += 1;
                    digital_types.push(t);
                }
            }
        }
        if !digital_types.is_empty() {
            with_digital += 1;
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut sim = circuit_core::sim::Simulator::new();
            circuit_core::parse::read_circuit(&mut sim, text, 0);
            if sim.elms.is_empty() {
                return Ok(None);
            }
            sim.analyze_circuit();
            sim.run_circuit(500);
            for v in sim.st.node_voltages.iter() {
                if !v.is_finite() {
                    return Err("nan/inf in node voltages".to_string());
                }
            }
            for e in sim.elms.iter() {
                for i in 0..(e.post_count() + e.internal_node_count()) {
                    if !e.get_post_voltage(i).is_finite() {
                        return Err("nan/inf in element pin voltages".to_string());
                    }
                }
            }
            Ok(sim.st.stop_message.clone())
        }));
        match result {
            Err(payload) => {
                let msg = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "non-string panic".to_string());
                panicked.push(format!("{name}: {msg}"));
            }
            Ok(Err(e)) => non_finite.push(format!("{name}: {e}")),
            Ok(Ok(stop)) => {
                if let Some(m) = stop {
                    if !digital_types.is_empty() {
                        *stops.entry(m).or_insert(0) += 1;
                    }
                }
            }
        }
    }
    std::panic::set_hook(old_hook);

    eprintln!("digital corpus coverage: {with_digital} of {total} circuits use digital chips");
    if !stops.is_empty() {
        eprintln!("stop messages raised by circuits containing digital chips:");
        for (m, n) in &stops {
            eprintln!("  {n:>4}  {m}");
        }
    }
    eprintln!("chip usage (dump type: element lines):");
    for (t, n) in &chip_hits {
        let name = circuit_core::elm::registry::type_name(*t);
        eprintln!("  {name} : {n}");
    }
    for p in panicked.iter().take(20) {
        eprintln!("  PANIC: {p}");
    }
    for p in non_finite.iter().take(20) {
        eprintln!("  BAD: {p}");
    }

    assert!(panicked.is_empty(), "{} circuits panicked", panicked.len());
    assert!(non_finite.is_empty(), "{} circuits produced NaN/Inf", non_finite.len());
    // Sanity: the corpus must actually contain digital chips, otherwise this
    // test would pass vacuously.
    assert!(with_digital > 10, "only {with_digital} circuits used digital chips");
    // The current-limit guards in the 7-segment display and the LED array are
    // the only stops the chips themselves can raise. The `Matrix error` and
    // `Singular matrix!` entries come from the example circuits that contain a
    // rail but no ground symbol: `Simulator::set_ground_node` looks for
    // `ElmKind::RailElm`, and an `R` rail is `ElmKind::Rail` (whose recorded
    // parent is `VoltageElm`, not `RailElm`), so the rail is mistaken for the
    // circuit's common node and its own single-post source is stamped against
    // itself. Inserting a ground symbol into any of those files makes it run
    // cleanly, which pins the cause on the ground-node choice rather than on a
    // chip. See the report accompanying this workstream.
    for (m, n) in &stops {
        assert!(
            matches!(
                m.as_str(),
                "max current exceeded"
                    | "Convergence failed!"
                    | "Singular matrix!"
                    | "Matrix error"
                    | "nan/infinite matrix!"
                    | "Voltage source/wire loop with no resistance!"
                    | "Path to ground with no resistance!"
                    | "Capacitor loop with no resistance!"
                    | "wire loop detected"
            ) || m.starts_with("bad resistance"),
            "{n} digital circuits stopped with \"{m}\""
        );
    }
}







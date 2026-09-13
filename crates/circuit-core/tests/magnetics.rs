// SPDX-License-Identifier: GPL-2.0-or-later
//! Magnetics, electromechanical and energy-storage elements.
//!
//! Every circuit here is small enough that its answer can be derived by hand
//! from circuit theory; the derivation is in a comment above the assertion.

mod harness;

use circuit_core::elm::ElmKind;
use harness::*;

/// Voltage at one of an element's posts (posts and internal nodes share the
/// `get_node` numbering, which keeps multi-terminal elements easy to probe).
fn node_v(c: &Circuit, elm: usize, post: usize) -> f64 {
    c.v_node(c.sim.elms[elm].get_node(post) as usize)
}

/// The `n`-th info-panel line this element would show.
fn info_line(c: &Circuit, elm: usize, n: usize) -> String {
    let mut info = vec![String::new(); 10];
    c.sim.elms[elm].get_info(&mut info);
    info[n].clone()
}

// =========================================================================
// Potentiometer (174)
// =========================================================================

/// 10 V across the track, wiper unloaded. The track splits into
/// R1 = Rmax*pos (top to wiper) and R2 = Rmax*(1-pos) (wiper to bottom), so
/// with the wiper drawing no current Vw = 10 * R2/(R1+R2) = 10*(1-pos).
///
/// The wiper post is derived geometry: for a horizontal pot of length 64 the
/// original places it at (x1 + 32, y1 - 16), which is where the load below is
/// attached.
fn pot_divider(pos: f64) -> f64 {
    let body = format!(
        "v 0 32 0 0 0 0 40 10 0 0 0.5\n\
         g 0 32 0 48 0\n\
         174 0 0 64 0 1 1000 {} Resistance\n\
         g 64 0 64 16 0\n",
        pos
    );
    let mut c = Circuit::new(&body);
    c.run_until_settled();
    c.assert_clean();
    let pot = c.elm(ElmKind::Pot);
    node_v(&c, pot, 2)
}

#[test]
fn potentiometer_divider_tracks_the_wiper_position() {
    // The Scrollbar the original drives the wiper with maps its 0..100 range
    // onto position = v*.0099 + .005, so 0 % and 100 % are 0.005 and 0.995,
    // not 0 and 1 (which would divide by zero in stamp()).
    assert_close(pot_divider(0.005), 9.95, 1e-4, "wiper at 0 %");
    assert_close(pot_divider(0.5), 5.0, 1e-4, "wiper at 50 %");
    assert_close(pot_divider(0.995), 0.05, 1e-4, "wiper at 100 %");
}

#[test]
fn potentiometer_wiper_divider_ratio_is_exact_at_quarter_positions() {
    for (pos, frac) in [(0.25, 0.75), (0.5, 0.5), (0.75, 0.25)] {
        assert_close(
            pot_divider(pos),
            10.0 * frac,
            1e-4,
            &format!("wiper fraction at pos {pos}"),
        );
    }
}

/// Rheostat: only the top half of the track is used, with the wiper feeding a
/// 1 kΩ load. R1 = 1000*pos is in series with the load across 10 V, so
/// I = 10/(R1+1000) and Vw = 1000*I.
#[test]
fn potentiometer_as_a_rheostat_limits_the_load_current() {
    let body = "\
v 0 32 0 0 0 0 40 10 0 0 0.5
g 0 32 0 48 0
174 0 0 64 0 1 1000 0.5 Resistance
w 32 -16 96 -16 0
r 96 -16 96 32 0 1000
g 96 32 96 48 0
";
    let mut c = Circuit::new(body);
    c.run_until_settled();
    c.assert_clean();

    let pot = c.elm(ElmKind::Pot);
    let load = c
        .sim
        .elms
        .iter()
        .position(|e| e.kind() == ElmKind::Resistor)
        .unwrap();
    // R1 = 500 Ω, so the loop is 500 + 1000 across 10 V.
    let i = 10.0 / 1500.0;
    assert_close(node_v(&c, pot, 2), 1000.0 * i, 1e-4, "wiper voltage");
    assert_close(c.current(load), i, 1e-4, "load current");
    assert_close(
        (node_v(&c, pot, 0) - node_v(&c, pot, 2)) / i,
        500.0,
        1e-3,
        "top half of the track",
    );
}

// =========================================================================
// Transformer ('T')
// =========================================================================

/// The transformer lays its windings out with `point2.y = point1.y`, so a
/// 100-unit body has posts at (0,0)/(0,32) for winding 1 and (100,0)/(100,32)
/// for winding 2.
///
/// `v` between (0,0) and (0,32) drives winding 1; the load sits across
/// winding 2. The source is a cosine (phase π/2) so that the flux starts at
/// zero and there is no magnetising inrush to average out.
fn transformer_body(spec: &str, load: f64) -> String {
    format!(
        "v 0 32 0 0 0 1 1000 10 0 1.5707963267948966 0.5\n\
         T 0 0 100 0 0 {spec}\n\
         g 0 32 0 48 0\n\
         r 100 0 100 32 0 {load}\n"
    )
}

/// `T` fields: inductance, ratio, current0, current1, couplingCoef.
fn transformer_body_ac(inductance: f64, ratio: f64, coupling: f64, load: f64) -> String {
    transformer_body(&format!("{inductance} {ratio} 0 0 {coupling}"), load)
}

#[test]
fn transformer_is_one_to_one_for_ac() {
    let mut c = Circuit::new(&transformer_body_ac(4.0, 1.0, 0.99999, 1000.0));
    // Two periods of a 1 kHz cosine: 2000 steps at the 5 µs timestep.
    c.run(400);
    c.assert_clean();

    let tr = c.elm(ElmKind::Transformer);
    let v1 = node_v(&c, tr, 0) - node_v(&c, tr, 2);
    let v2 = node_v(&c, tr, 1) - node_v(&c, tr, 3);

    // Driven from a cosine at a whole number of periods; with the source's
    // post 0 grounded at (0,32) and its post 1 at (0,0), v1 = +10 V.
    assert_close(v1, 10.0, 1e-3, "primary voltage at the peak");
    // Ideal transformer: v2 = ratio*v1, and the same sign (the dots are at the
    // post-0/post-1 ends, so the windings are in phase).
    assert_close(v2 / v1, 1.0, 2e-3, "secondary/primary voltage ratio");
}

#[test]
fn transformer_halves_voltage_and_doubles_current_at_ratio_half() {
    // ratio = 0.5 means the secondary has half the turns: L2 = L1*ratio^2.
    let mut c = Circuit::new(&transformer_body_ac(4.0, 0.5, 0.99999, 1000.0));
    c.run(400);
    c.assert_clean();

    let tr = c.elm(ElmKind::Transformer);
    let src = c.elm(ElmKind::Voltage);
    let load = c.elm(ElmKind::Resistor);
    let v1 = node_v(&c, tr, 0) - node_v(&c, tr, 2);
    let v2 = node_v(&c, tr, 1) - node_v(&c, tr, 3);

    assert_close(v1, 10.0, 1e-3, "primary voltage");
    assert_close(v2, 5.0, 2e-3, "secondary voltage is halved");
    // 5 V across 1 kΩ.
    assert_close(c.current(load).abs(), 5e-3, 1e-3, "secondary current");
    // Reflected through the turns ratio: i1 = i2*ratio = 2.5 mA.
    assert_close(c.current(src).abs(), 2.5e-3, 1e-2, "primary current");
    // Power in equals power out (the magnetising current is purely reactive
    // and is at zero at the voltage peak, so this is exact at this instant).
    let p_in = (v1 * c.current(src)).abs();
    let p_out = v2.abs() * c.current(load).abs();
    assert_close(p_in, p_out, 5e-3, "P_in vs P_out");
    assert_close(p_out, 5.0 * 5e-3, 1e-3, "P_out = V^2/R");
}

/// A resistive primary path makes di1/dt vanish in the steady state, so the
/// secondary sees nothing: v2 = M*di1/dt + L2*di2/dt = 0.
#[test]
fn transformer_blocks_dc() {
    // The transformer's posts: winding 1 is (0,32)-(0,64) and winding 2 is
    // (100,32)-(100,64), because setPoints copies point1.y onto point2.y.
    let body = "\
v 0 0 -32 0 0 0 40 10 0 0 0.5
g 0 0 0 16 0
r -32 0 0 32 0 100
T 0 32 100 32 0 0.01 1 0 0 0.999
w 0 64 0 0 0
r 100 32 100 64 0 10000
";
    let mut c = Circuit::new(body);
    // The reflected 10 kΩ load makes τ = L/R = 1 µs.
    c.run(10_000);
    c.assert_clean();
    let tr = c.elm(ElmKind::Transformer);
    let src = c.elm(ElmKind::Voltage);
    let v1 = node_v(&c, tr, 0) - node_v(&c, tr, 2);
    let v2 = node_v(&c, tr, 1) - node_v(&c, tr, 3);
    // The winding carries a constant 10 V/10.1 kΩ = 0.99 mA, so di/dt = 0 and
    // the winding voltage collapses to zero.
    assert_abs(v1, 0.0, 0.05, "no DC voltage across the winding");
    assert_close(c.current(src).abs(), 0.1, 1e-2, "steady DC current");
    assert_abs(v2, 0.0, 1e-3, "no DC across the secondary");
}

// =========================================================================
// Tapped transformer (169)
// =========================================================================

/// `169 0 0 64 0`: post 0 (0,0) and post 1 (0,64) are the primary, posts 2, 3
/// and 4 at (64,0), (64,32), (64,64) are the two secondary halves, with post 3
/// the centre tap.
fn tapped_body(ratio: f64) -> String {
    // 169 fields: inductance, ratio, i0, i1, i2, couplingCoef — six, unlike
    // the transformer's five, because the tap carries its own current.
    format!(
        "v 0 64 0 0 0 1 100 10 0 1.5707963267948966 0.5\n\
         169 0 0 64 0 0 4 {ratio} 0 0 0 0.999\n\
         g 0 64 0 80 0\n\
         g 64 32 64 48 0\n\
         r 64 0 64 32 0 1000\n\
         r 64 32 64 64 0 1000\n"
    )
}

#[test]
fn tapped_transformer_centre_tap_is_at_half_the_winding_voltage() {
    let mut c = Circuit::new(&tapped_body(1.0));
    // Two whole periods of the 100 Hz cosine, so the drive is back at its
    // +10 V peak: 2000 steps of 5 µs.
    c.run(2000);
    c.assert_clean();
    let t = c.elm(ElmKind::TappedTransformer);

    let v1 = node_v(&c, t, 0) - node_v(&c, t, 1);
    let v_hi = node_v(&c, t, 2) - node_v(&c, t, 3);
    let v_lo = node_v(&c, t, 3) - node_v(&c, t, 4);
    assert_close(v1, 10.0, 1e-3, "primary voltage");
    // l2 = L*ratio^2/4 per half, so M1/L1 = ratio/2 and each half gets half
    // of the 10 V the loaded secondary develops.
    assert_close(v_hi / v1, 0.5, 5e-3, "upper half secondary");
    assert_close(v_lo / v1, 0.5, 5e-3, "lower half secondary");
    // The two halves carry the same current (the tap carries none), so they
    // are equal and the tap sits exactly between the ends.
    assert_close(v_hi, v_lo, 1e-2, "halves match");
    assert_abs(
        node_v(&c, t, 2) + node_v(&c, t, 4) - 2.0 * node_v(&c, t, 3),
        0.0,
        1e-3,
        "tap at midpoint",
    );
}

/// Full-wave rectifier: each secondary end feeds a diode into a common load,
/// with the centre tap as the return. Vp = 5 V per half winding.
///
/// The diode is the default model (Is = 1e-14 A, n = 1, Vt = 25.852 mV), so
/// its drop is Vt*ln(i/Is+1) with no series resistance. Solving
/// 5 sin θ = Vt ln(i/Is + 1) + 1000 i over the conduction angle and averaging
/// gives 2.537 V, and the peak comes out at 4.307 V — those are what a
/// 1 kΩ resistive load must produce.
#[test]
fn tapped_transformer_full_wave_rectifier() {
    let body = "\
v 0 64 0 0 0 1 100 10 0 1.5707963267948966 0.5
169 0 0 64 0 0 4 1 0 0 0 0.999
g 0 64 0 80 0
d 64 0 160 0 2 default
d 64 64 160 64 2 default
w 160 64 160 0 0
r 160 0 160 96 0 1000
w 64 32 160 96 0
";
    let mut c = Circuit::new(body);
    c.assert_clean();
    // Skip the first cycle: the diodes start from a zero state.
    c.run(2000);

    // Sample the output over two cycles of the 100 Hz drive (2000 steps
    // each). The output is measured against the centre tap, which is the
    // rectifier's return.
    let mut lo = f64::MAX;
    let mut hi = f64::MIN;
    let mut sum = 0.0;
    let mut n = 0;
    for _ in 0..40 {
        for _ in 0..100 {
            c.run(1);
            let v = c.v(160, 0) - c.v(64, 32);
            lo = lo.min(v);
            hi = hi.max(v);
            sum += v;
            n += 1;
        }
    }
    c.assert_clean();
    assert!(hi > 0.0, "the rectifier produced no output at all");
    assert!(
        lo > -0.05,
        "output should never go negative without a filter, got {lo}"
    );
    let avg = sum / n as f64;
    // The exact diode+load solve gives a 4.307 V peak and a 2.537 V average;
    // the simulator's Newton tolerance and the peak sampling move the peak by
    // a couple of tenths, so the peak is checked against the conduction band
    // and the average against both the analytic value and 2*Vpk/pi.
    assert_between(hi, 4.1, 4.9, "rectified peak");
    assert_close(avg, 2.537, 0.1, "rectified average");
    assert_close(avg, 2.0 * hi / std::f64::consts::PI, 0.10, "2*Vpk/pi");
}

// =========================================================================
// Transmission line (171)
// =========================================================================

/// Source side: 10 V DC through a 75 Ω source resistance into post 2 of the
/// line; posts 0 and 1 are the returns the element requires to sit at 0 V.
/// Far side: the load across posts 3 and 1.
///
/// `171 0 0 400 0 0 <delay> 75 64 0` puts posts 0/1 at (0,64)/(400,64) and
/// posts 2/3 at (0,0)/(400,0).
fn line_body(load: f64) -> String {
    // delay 3e-7 s with a 5e-12 s timestep is 60000 steps; use 1e-8 s instead
    // so a transit is 2000 steps at the same timestep.
    format!(
        "v -32 0 -64 0 0 0 40 10 0 0 0.5\n\
         g -32 0 -32 16 0\n\
         r -64 0 0 0 0 75\n\
         171 0 0 400 0 0 1.0E-8 75 64 0\n\
         g 0 64 0 80 0\n\
         r 400 0 400 64 0 {load}\n\
         g 400 64 400 80 0\n"
    )
}

#[test]
fn transmission_line_delivers_a_step_after_the_delay() {
    let mut c = Circuit::with_options(
        "$ 1 0.000000000005 10.2 50 5 50 0.00000000005",
        &line_body(75.0),
    );
    c.assert_clean();
    let line = c.elm(ElmKind::TransLine);

    // A matched source resistance halves the source voltage at the line's
    // input: V = 10*75/(75+75) = 5 V, which is the incident wave amplitude.
    // One transit is (delay/timestep) - 1 steps, 1999 here.
    c.run(1000);
    assert_close(c.v(0, 0), 5.0, 1e-3, "input step");
    assert_abs(node_v(&c, line, 3), 0.0, 1e-3, "far end before the delay");

    c.run(1100);
    // The far end presents 2*Vinc behind its own Z0, so a matched load
    // settles at exactly Vinc = 5 V.
    assert_abs(node_v(&c, line, 3), 5.0, 0.05, "far end after the delay");

    // Matched termination: no reflection, so the input stays put.
    c.run(3000);
    assert_close(c.v(0, 0), 5.0, 1e-3, "input after the round trip");
}

#[test]
fn transmission_line_reflects_from_a_mismatched_termination() {
    // Γ = (300-75)/(300+75) = 0.6.
    let mut c = Circuit::with_options(
        "$ 1 0.000000000005 10.2 50 5 50 0.00000000005",
        &line_body(300.0),
    );
    c.assert_clean();
    c.run(3000); // one transit plus a little
    let before = c.v(0, 0);
    c.run(3000); // the reflection has had time to come back
    let after = c.v(0, 0);
    assert_close(before, 5.0, 1e-2, "input before the reflection returns");
    assert!(
        (after - before).abs() > 0.1,
        "a 300 Ω load on a 75 Ω line must reflect: {before} -> {after}"
    );
}

// =========================================================================
// Relay (178)
// =========================================================================

/// `178 0 0 100 0 0 1 0.2 0 0.05 1e6 0.02 20` lays out a single pole with its
/// common at (0,0), throw 1 at (50,-16), throw 2 at (100,16), and the coil
/// between (0,32) and (0,48).
///
/// The contact circuit is 5 V through 100 Ω into throw 2, with the common
/// grounded; throw 1 is left open. Coil drive decides which throw is closed.
fn relay_body(coil_volts: f64) -> String {
    format!(
        "v 0 48 0 32 0 0 40 {coil_volts} 0 0 0.5\n\
         g 0 48 0 64 0\n\
         g 0 0 0 -16 0\n\
         178 0 0 100 0 0 1 0.2 0 0.05 1e6 0.02 20\n\
         v 0 0 -64 0 0 0 40 5 0 0 0.5\n\
         r -64 0 100 16 0 100\n"
    )
}

#[test]
fn relay_contact_closes_above_the_coil_threshold() {
    // 5 V across the 20 Ω coil gives 0.25 A, far above the 0.02 A threshold,
    // so the common connects to throw 2 through r_on = 0.05 Ω:
    // I = 5/(100+0.05) = 49.975 mA.
    let mut c = Circuit::new(&relay_body(5.0));
    c.run_until_settled();
    c.assert_clean();
    let relay = c.elm(ElmKind::Relay);
    let load = c.elm(ElmKind::Resistor);
    assert_close(
        node_v(&c, relay, 3) - node_v(&c, relay, 4),
        5.0,
        1e-3,
        "coil voltage",
    );
    assert_close(
        c.current(load),
        5.0 / 100.05,
        2e-2,
        "closed contact current",
    );
    assert_eq!(info_line(&c, relay, 0), "relay (on)");
}

#[test]
fn relay_contact_stays_open_below_the_coil_threshold() {
    // 0.2 V across 20 Ω is 10 mA, half the 0.02 A operate current, so the
    // common stays on throw 1 and throw 2 only sees leakage:
    // I = 5/(100+1e6) ≈ 5 µA.
    let mut c = Circuit::new(&relay_body(0.2));
    c.run_until_settled();
    c.assert_clean();
    let relay = c.elm(ElmKind::Relay);
    let load = c.elm(ElmKind::Resistor);
    assert_close(
        node_v(&c, relay, 3) - node_v(&c, relay, 4),
        0.2,
        1e-3,
        "coil voltage",
    );
    assert_abs(c.current(load), 0.0, 1e-4, "open contact current");
    assert_eq!(info_line(&c, relay, 0), "relay (off)");
}

// =========================================================================
// Time delay relay (414)
// =========================================================================

/// `414 0 0 0 0 0 <onDelay> <offDelay> <onR> <offR>` at (0,0) puts "Vin" at
/// (0,32), "gnd" at (96,32), "in" at (0,0) and "out" at (96,0).
fn tdr_body(on_delay: f64) -> String {
    format!(
        "v 0 48 0 32 0 0 40 5 0 0 0.5\n\
         g 0 48 0 64 0\n\
         w 96 32 128 32 0\n\
         g 128 32 128 48 0\n\
         414 0 0 0 0 0 {on_delay} 0 1 10e6\n\
         v 0 -32 0 -16 0 0 40 5 0 0 0.5\n\
         g 0 -32 0 -48 0\n\
         r 0 0 0 -16 0 100\n\
         w 96 0 128 0 0\n\
         g 128 0 128 16 0\n"
    )
}

#[test]
fn time_delay_relay_respects_its_delay() {
    // Vin rises at t = 0, so the contact closes at t = 1 ms: 200 steps of
    // 5 µs. Before that the 10 MΩ off-resistance leaves I = 5/10000001 A.
    let mut c = Circuit::new(&tdr_body(1e-3));
    c.assert_clean();
    let load = c.elm(ElmKind::Resistor);
    let _ = c.elm(ElmKind::TimeDelayRelay);

    c.run(100); // t = 0.5 ms
    assert_abs(
        c.current(load).abs(),
        5.0 / 10000001.0,
        1e-8,
        "delayed contact still open",
    );

    c.run(400); // t = 2.5 ms
    c.assert_clean();
    // On resistance 1 Ω in series with the 100 Ω load.
    assert_close(
        c.current(load).abs(),
        5.0 / 101.0,
        1e-3,
        "contact closed after the delay",
    );
}

#[test]
fn time_delay_relay_is_off_before_the_delay() {
    let mut c = Circuit::new(&tdr_body(10e-3));
    let load = c.elm(ElmKind::Resistor);
    c.run(1000); // t = 5 ms, half of the 10 ms delay
    assert_abs(
        c.current(load).abs(),
        5.0 / 10000001.0,
        1e-8,
        "still open at half the delay",
    );
    c.run(2000); // t = 15 ms
    assert_close(
        c.current(load).abs(),
        5.0 / 101.0,
        1e-3,
        "closed after the delay",
    );
}

// =========================================================================
// DC motor (415)
// =========================================================================

/// `415 x1 y1 x2 y2 f L R K Kb J b gear tau`, posts at the two ends of the
/// body. Steady state:
///   i = V/(R + K*Kb/b)      and      speed = K*i/b
/// so speed = K*V/(b*R + K*Kb).
fn motor_body(params: &str, volts: f64) -> String {
    format!(
        "v 0 64 0 0 0 0 40 {volts} 0 0 0.5\n\
         g 0 64 0 80 0\n\
         415 0 0 64 0 0 {params}\n\
         g 64 0 64 16 0\n"
    )
}

/// L=1 mH and J=1e-4 settle in a few ms instead of the original's seconds;
/// neither appears in the steady-state answer.
const MOTOR_FAST: &str = "0.001 1 0.15 0.15 0.0001 0.05 1 0";

#[test]
fn dc_motor_speed_is_proportional_to_the_supply() {
    for (volts, speed) in [(10.0, 20.690), (5.0, 10.345)] {
        let mut c = Circuit::new(&motor_body(MOTOR_FAST, volts));
        c.run(4000); // 20 ms
        c.assert_clean();
        let m = c.elm(ElmKind::DcMotor);
        // i = V/(R + K*Kb/b) = V/1.45
        let i = volts / (1.0 + 0.15 * 0.15 / 0.05);
        assert_close(c.current(m), i, 5e-3, "armature current");
        // speed = K*i/b, reported as 60*|speed|/(2π) RPM.
        let rpm: f64 = info_line(&c, m, 3)
            .split('=')
            .nth(1)
            .unwrap()
            .trim()
            .trim_end_matches("RPM")
            .trim()
            .parse()
            .unwrap();
        assert_close(
            rpm * 2.0 * std::f64::consts::PI / 60.0,
            speed,
            5e-3,
            "speed",
        );
    }
}

#[test]
fn dc_motor_current_rises_with_a_mechanical_load() {
    // Raising b (friction) slows the motor and makes it draw more armature
    // current: i = V/(R + K*Kb/b) rises with b, speed = K*i/b falls.
    let mut light = Circuit::new(&motor_body(MOTOR_FAST, 10.0));
    light.run(4000);
    let mut loaded = Circuit::new(&motor_body("0.001 1 0.15 0.15 0.0001 0.2 1 0", 10.0));
    loaded.run(4000);
    let (lm, hm) = (light.elm(ElmKind::DcMotor), loaded.elm(ElmKind::DcMotor));

    let i_light = 10.0 / (1.0 + 0.15 * 0.15 / 0.05);
    let i_loaded = 10.0 / (1.0 + 0.15 * 0.15 / 0.2);
    assert_close(light.current(lm), i_light, 5e-3, "light load current");
    assert_close(loaded.current(hm), i_loaded, 5e-3, "heavy load current");
    assert!(
        i_loaded > i_light,
        "a heavier mechanical load draws more current"
    );
}

// =========================================================================
// Fuse (404)
// =========================================================================

/// `404 x1 y1 x2 y2 f R i2t heat blown`. The melt accumulator gains i²·dt per
/// step and loses i2t·dt/3, so with i2t = 1.0 J the threshold is
/// i = sqrt(1/3) = 0.577 A and 2 A melts it in 1/(4-1/3) = 0.273 s.
fn fuse_body(load: f64) -> String {
    format!(
        "v 0 64 0 0 0 0 40 10 0 0 0.5\n\
         g 0 64 0 80 0\n\
         404 0 0 64 0 0 1 1 0 false\n\
         w 64 0 128 0 0\n\
         r 128 0 128 64 0 {load}\n\
         g 128 64 128 80 0\n"
    )
}

#[test]
fn fuse_carries_its_rating_but_blows_above_it() {
    // 1 Ω fuse + 19 Ω load across 10 V: 0.5 A, below the 0.577 A threshold,
    // so the accumulator stays at zero for ever.
    let mut c = Circuit::with_options("$ 1 0.0001 10.2 50 5 50 0.00000000005", &fuse_body(19.0));
    c.run(2000); // 0.2 s
    c.assert_clean();
    let fuse = c.elm(ElmKind::Fuse);
    assert_close(c.current(fuse).abs(), 0.5, 1e-3, "rated current");
    assert_eq!(info_line(&c, fuse, 0), "fuse");

    // 1 Ω + 4 Ω across 10 V: 2 A, which melts the fuse at t = 0.273 s.
    let mut c = Circuit::with_options("$ 1 0.0001 10.2 50 5 50 0.00000000005", &fuse_body(4.0));
    c.run(2000); // 0.2 s: not yet
    let fuse = c.elm(ElmKind::Fuse);
    assert_close(
        c.current(fuse).abs(),
        2.0,
        1e-3,
        "over-current before melting",
    );
    assert_eq!(info_line(&c, fuse, 0), "fuse", "must not have blown yet");

    c.run(2000); // 0.4 s: past the melt time
    c.assert_clean();
    assert_eq!(info_line(&c, fuse, 0), "fuse (blown)");
    // The blown resistance is 1e9 Ω, so the current is essentially zero.
    assert_abs(c.current(fuse), 0.0, 1e-6, "open after blowing");
}

// =========================================================================
// Spark gap (187)
// =========================================================================

/// `187 x1 y1 x2 y2 f <Ron> <Roff> <breakdown> <holdcurrent>`.
fn spark_body(kind: &str) -> String {
    format!(
        "v 0 64 0 0 0 {kind}\n\
         g 0 64 0 80 0\n\
         187 0 0 64 0 0 1000 1e9 20 0.01\n\
         w 64 0 128 0 0\n\
         r 128 0 128 64 0 1000\n\
         g 128 64 128 80 0\n"
    )
}

#[test]
fn spark_gap_stays_off_below_breakdown() {
    // 10 V DC and a 20 V breakdown: with Roff = 1e9 the gap holds
    // 10*1e9/(1e9+1000) = 9.99999 V and never fires.
    let mut c = Circuit::new(&spark_body("0 40 10 0 0 0.5"));
    c.run(500);
    c.assert_clean();
    let g = c.elm(ElmKind::SparkGap);
    assert_eq!(info_line(&c, g, 3), "off");
    assert_abs(
        node_v(&c, g, 0) - node_v(&c, g, 1),
        10.0,
        0.01,
        "holding voltage",
    );
}

#[test]
fn spark_gap_fires_above_breakdown_and_stays_on() {
    // 30 V through 1 kΩ: the gap sees 30 V (above the 20 V breakdown), fires,
    // and then holds 30*1000/2000 = 15 V at 15 mA — above the 10 mA hold.
    let mut c = Circuit::new(&spark_body("0 40 30 0 0 0.5"));
    c.run(500);
    c.assert_clean();
    let g = c.elm(ElmKind::SparkGap);
    assert_eq!(info_line(&c, g, 3), "on");
    assert_close(
        node_v(&c, g, 0) - node_v(&c, g, 1),
        15.0,
        1e-2,
        "arc voltage",
    );
    assert_close(c.current(g).abs(), 15e-3, 1e-2, "arc current above holding");
}

#[test]
fn spark_gap_quenches_when_the_current_falls_below_holding() {
    // A 50 Hz square wave swinging 0..50 V through 1 kΩ. In the high half the
    // gap fires (25 V, 25 mA > 10 mA hold); in the low half both conditions
    // for conduction fail, so it quenches and stays off.
    let mut c = Circuit::new(&spark_body("2 50 25 25 0 0.5"));
    c.assert_clean();
    let g = c.elm(ElmKind::SparkGap);

    c.run(800); // t = 4 ms, in the high half
    assert_eq!(info_line(&c, g, 3), "on");
    c.run(2200); // t = 15 ms, in the low half
    c.assert_clean();
    assert_eq!(info_line(&c, g, 3), "off");
}

// =========================================================================
// Memristor ('m')
// =========================================================================

/// `m x1 y1 x2 y2 f <Ron> <Roff> <dopeWidth> <totalWidth> <mobility> [i]`.
/// The doped width drifts by dt*mobility*Ron*i/totalWidth per step, and the
/// resistance interpolates R = Ron*w/total + Roff*(1-w/total).
///
/// With total = 100 nm and 1e-10 m²/sV, a 10 V square wave through 100 kΩ
/// (≈86 µA) moves w at 4.3e-11 m per 5 µs step, i.e. 0.86 of the width in
/// 10 ms — slow enough to watch and fast enough to measure.
fn memristor_body(wave: &str) -> String {
    format!(
        "v 0 32 0 0 0 {wave}\n\
         g 0 32 0 48 0\n\
         r 0 0 0 -32 0 100000\n\
         m 0 -32 64 -32 0 100 16000 0 1e-7 1e-10 0\n\
         g 64 -32 64 -48 0\n"
    )
}

const SQUARE_50HZ: &str = "2 50 10 0 0 0.5";

#[test]
fn memristor_resistance_follows_the_charge_and_remembers_it() {
    let mut c = Circuit::new(&memristor_body(SQUARE_50HZ));
    c.assert_clean();
    let m = c.elm(ElmKind::Memristor);

    // One step: start_iteration computes R from the (still zero) doped width.
    c.run(1);
    let r0 = c.scope_value(m, 2);
    assert_close(r0, 16000.0, 1e-3, "starts fully undoped");

    c.run(1000); // 5 ms: half of the first (positive) half-cycle
    let r1 = c.scope_value(m, 2);
    c.run(1000); // 10 ms: end of the positive half
    let r2 = c.scope_value(m, 2);
    assert!(
        r1 < r0 * 0.9,
        "resistance falls while charge flows one way: {r0} -> {r1}"
    );
    assert!(r2 < r1, "and keeps falling: {r1} -> {r2}");

    // The drive flips at 10 ms; the state must not reset.
    c.run(400); // 2 ms into the negative half
    let r3 = c.scope_value(m, 2);
    assert!(
        r3 < r0 * 0.6 && r3 > r2,
        "the memristor remembers its state and starts un-doping: {r2} -> {r3}"
    );

    c.run(1600); // back to 20 ms, a full cycle
    let r4 = c.scope_value(m, 2);
    assert!(
        r4 > r3,
        "reversing the current un-dopes it again: {r3} -> {r4}"
    );
    assert!(r4 <= r0 + 1.0, "but never past the undoped end");
}

// =========================================================================
// Corpus coverage
// =========================================================================

/// Every bundled circuit must survive a load, an analysis and a short run
/// without panicking, and must leave finite node voltages.
///
/// Circuits that use one of this module's dump types are listed separately:
/// those are the ones this workstream can break. Panics from other families'
/// elements are reported but do not fail this test.
/// The bundled circuits, loaded through [`bundled_circuits`] when it can find
/// them and otherwise from the manifest-relative path.
///
/// `harness::bundled_circuits` looks for the reference checkout *beside* this
/// crate, which is one directory level lower than this workspace is laid out,
/// so in practice the fallback is the one that finds anything.
fn corpus_circuits() -> Vec<(String, String)> {
    let files = bundled_circuits();
    if !files.is_empty() {
        return files;
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../circuitjs1/src/com/lushprojects/circuitjs1/public/circuits");
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut paths: Vec<_> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
            .collect();
        paths.sort();
        for f in paths {
            if let Ok(text) = std::fs::read_to_string(&f) {
                out.push((f.file_name().unwrap().to_string_lossy().to_string(), text));
            }
        }
    }
    out
}

#[test]
fn bundled_circuits_run_without_panicking() {
    let files = corpus_circuits();
    if files.is_empty() {
        eprintln!("corpus not found; skipping");
        return;
    }

    // The dump types this module contributes (CrystalElm is not ported).
    const MINE: &[i32] = &[
        174, 'T' as i32, 169, 406, 171, 178, 414, 415, 404, 187, 'm' as i32,
    ];
    let uses_mine = |text: &str| -> bool {
        text.lines().any(|l| {
            l.split_whitespace()
                .next()
                .and_then(|t| {
                    let f = t.chars().next()?;
                    if f.is_ascii_digit() {
                        t.parse::<i32>().ok()
                    } else {
                        Some(f as i32)
                    }
                })
                .map(|t| MINE.contains(&t))
                .unwrap_or(false)
        })
    };

    let old_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    let mut exercised = 0usize;
    let mut panicked_mine: Vec<String> = Vec::new();
    let mut stopped_mine: Vec<(String, String)> = Vec::new();
    let mut non_finite: Vec<String> = Vec::new();
    let mut panicked_other = 0usize;

    for (name, text) in &files {
        let mine = uses_mine(text);
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), String> {
                let mut c = Circuit::from_text(text);
                if c.sim.elms.is_empty() {
                    // Nothing parsed at all: not a run this module can claim.
                    return Err("empty".to_string());
                }
                if let Some(m) = c.sim.st.stop_message.clone() {
                    return Err(m);
                }
                c.run(500);
                for v in &c.sim.st.node_voltages {
                    if !v.is_finite() {
                        return Err("non-finite node voltage".to_string());
                    }
                }
                if let Some(m) = c.sim.st.stop_message.clone() {
                    return Err(m);
                }
                Ok(())
            }));
        match result {
            Err(_) => {
                if mine {
                    panicked_mine.push(name.clone());
                } else {
                    panicked_other += 1;
                }
            }
            Ok(Err(msg)) => {
                if mine {
                    if msg == "non-finite node voltage" {
                        non_finite.push(name.clone());
                    } else {
                        stopped_mine.push((name.clone(), msg));
                    }
                }
            }
            Ok(Ok(())) => {
                if mine {
                    exercised += 1;
                }
            }
        }
    }
    std::panic::set_hook(old_hook);

    eprintln!(
        "magnetics corpus check over {} circuits: {} ran with this module's \
         elements, {} stopped with a known message, {} panicked (other \
         families: {panicked_other})",
        files.len(),
        exercised,
        stopped_mine.len(),
        panicked_mine.len()
    );
    for (n, m) in &stopped_mine {
        eprintln!("  stopped: {n}: {m}");
    }
    for n in &non_finite {
        eprintln!("  NON-FINITE: {n}");
    }

    assert!(
        panicked_mine.is_empty(),
        "circuits using this module's elements panicked: {panicked_mine:?}"
    );
    assert!(non_finite.is_empty(), "non-finite voltages: {non_finite:?}");
    assert!(
        exercised > 0,
        "no bundled circuit exercised any of this module's elements"
    );
}

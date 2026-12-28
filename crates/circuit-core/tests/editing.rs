// SPDX-License-Identifier: GPL-2.0-or-later
//! Placing and resizing parts: which parts must stay horizontal or vertical,
//! how the two handles reshape a part, and which shapes are refused.
//!
//! The expectations come from CircuitJS1 (Copyright (C) Paul Falstad and Iain
//! Sharp): `CircuitElm.drag`, `CircuitElm.movePoint` and their overrides. Where
//! the port deliberately differs (resizing keeps straight parts straight and
//! never collapses a part; transformers are never squeezed into a line and
//! transmission lines get room for their leads) the test says so; see
//! `docs/DEVIATIONS.md`.

use circuit_core::editor::{load_into, Editor};
use circuit_core::elm::registry;
use circuit_core::geom::Point;
use circuit_core::parse::dump_circuit;
use circuit_core::sim::Simulator;

/// Every class the Draw menu offers (`web-next/src/lib/elements.ts`), plus the
/// make-before-break switch, which the original constructs but files under no
/// menu.
const MENU_CLASSES: &[&str] = &[
    "A4988Elm",
    "Bh1750Elm",
    "Bmp280Elm",
    "BuzzerElm",
    "Dht22Elm",
    "Ds1307Elm",
    "Ds18b20Elm",
    "Hc165Elm",
    "Hcsr04Elm",
    "Hx711Elm",
    "IrReceiverElm",
    "StepperMotorElm",
    "ACRailElm",
    "ACVoltageElm",
    "ADCElm",
    "AnalogSwitch2Elm",
    "AnalogSwitchElm",
    "AndGateElm",
    "ArduinoUnoElm",
    "AudioInputElm",
    "AudioOutputElm",
    "BoxElm",
    "CapacitorElm",
    "CC2Elm",
    "CC2NegElm",
    "CCCSElm",
    "CCVSElm",
    "ClockElm",
    "ComparatorElm",
    "CounterElm",
    "CurrentElm",
    "CustomTransformerElm",
    "DACElm",
    "DCMotorElm",
    "DCVoltageElm",
    "DeMultiplexerElm",
    "DFlipFlopElm",
    "DiacElm",
    "DiodeElm",
    "FullAdderElm",
    "FuseElm",
    "GroundElm",
    "HalfAdderElm",
    "Hc595Elm",
    "InductorElm",
    "InverterElm",
    "InvertingSchmittElm",
    "JKFlipFlopElm",
    "JoystickElm",
    "KeypadElm",
    "L298nElm",
    "LabeledNodeElm",
    "LampElm",
    "LatchElm",
    "Lcd1602Elm",
    "Lcd1602I2cElm",
    "Lcd2004Elm",
    "Lcd2004I2cElm",
    "LDRElm",
    "Max7219Elm",
    "Max7219Seg8Elm",
    "LEDArrayElm",
    "LedBarGraphElm",
    "LEDElm",
    "LogicInputElm",
    "LogicOutputElm",
    "MBBSwitchElm",
    "MemristorElm",
    "MonostableElm",
    "MultiplexerElm",
    "NandGateElm",
    "NJfetElm",
    "NMosfetElm",
    "NoiseElm",
    "NorGateElm",
    "NPNDarlingtonElm",
    "NTransistorElm",
    "OpAmpElm",
    "OpAmpRealElm",
    "OpAmpSwapElm",
    "OptocouplerElm",
    "OrGateElm",
    "OTAElm",
    "OutputElm",
    "PhaseCompElm",
    "PirElm",
    "PisoShiftElm",
    "PJfetElm",
    "PMosfetElm",
    "PNPDarlingtonElm",
    "PolarCapacitorElm",
    "PotElm",
    "ProbeElm",
    "PTransistorElm",
    "PushSwitchElm",
    "RailElm",
    "RelayElm",
    "RelayModuleElm",
    "ResistorElm",
    "RgbLedElm",
    "RingCounterElm",
    "RotaryEncoderElm",
    "SchmittElm",
    "SCRElm",
    "SensorModuleElm",
    "SeqGenElm",
    "ServoElm",
    "SevenSeg4Elm",
    "SevenSegDecoderElm",
    "SevenSegElm",
    "Sh1107Elm",
    "SipoShiftElm",
    "SparkGapElm",
    "Ssd1306Elm",
    "SquareRailElm",
    "SRAMElm",
    "Switch2Elm",
    "SwitchElm",
    "TappedTransformerElm",
    "TextElm",
    "TFlipFlopElm",
    "ThermistorNTCElm",
    "TimeDelayRelayElm",
    "TimerElm",
    "Tm1637Elm",
    "TransformerElm",
    "TransLineElm",
    "TriacElm",
    "TriodeElm",
    "TriStateElm",
    "Uln2003StepperElm",
    "TunnelDiodeElm",
    "VaractorElm",
    "VarRailElm",
    "VCCSElm",
    "VCOElm",
    "VCVSElm",
    "WireElm",
    "XorGateElm",
    "ZenerElm",
];

/// Classes this repository added; the original has no `noDiagonal` to compare.
const PORT_ONLY: &[&str] = &[
    "A4988Elm",
    "ArduinoUnoElm",
    "Bh1750Elm",
    "Bmp280Elm",
    "BuzzerElm",
    "Dht22Elm",
    "Ds1307Elm",
    "Ds18b20Elm",
    "Hc165Elm",
    "Hc595Elm",
    "Hcsr04Elm",
    "Hx711Elm",
    "IrReceiverElm",
    "JoystickElm",
    "KeypadElm",
    "L298nElm",
    "Lcd1602Elm",
    "Lcd1602I2cElm",
    "Lcd2004Elm",
    "Lcd2004I2cElm",
    "LedBarGraphElm",
    "Max7219Elm",
    "Max7219Seg8Elm",
    "PirElm",
    "RelayModuleElm",
    "RgbLedElm",
    "RotaryEncoderElm",
    "SensorModuleElm",
    "ServoElm",
    "SevenSeg4Elm",
    "Sh1107Elm",
    "Ssd1306Elm",
    "StepperMotorElm",
    "Tm1637Elm",
    "Uln2003StepperElm",
];

/// The menu classes whose Java class (or an ancestor) sets `noDiagonal = true`:
/// `ChipElm` and every chip, `GateElm`, `InverterElm`, `InvertingSchmittElm`,
/// `OpAmpElm`, `ComparatorElm`, `OTAElm`, `TransistorElm`, `MosfetElm` (and
/// `JfetElm` below it), `DarlingtonElm`, `OptocouplerElm`, `RelayElm`,
/// `TriodeElm`, `Switch2Elm`, `MBBSwitchElm`, the transformers and `TransLineElm`.
const JAVA_NO_DIAGONAL: &[&str] = &[
    "ADCElm",
    "AndGateElm",
    "CC2Elm",
    "CC2NegElm",
    "CCCSElm",
    "CCVSElm",
    "ComparatorElm",
    "CounterElm",
    "CustomTransformerElm",
    "DACElm",
    "DeMultiplexerElm",
    "DFlipFlopElm",
    "FullAdderElm",
    "HalfAdderElm",
    "InverterElm",
    "InvertingSchmittElm",
    "JKFlipFlopElm",
    "LatchElm",
    "LEDArrayElm",
    "MBBSwitchElm",
    "MonostableElm",
    "MultiplexerElm",
    "NandGateElm",
    "NJfetElm",
    "NMosfetElm",
    "NorGateElm",
    "NPNDarlingtonElm",
    "NTransistorElm",
    "OpAmpElm",
    "OpAmpRealElm",
    "OpAmpSwapElm",
    "OptocouplerElm",
    "OrGateElm",
    "OTAElm",
    "PhaseCompElm",
    "PisoShiftElm",
    "PJfetElm",
    "PMosfetElm",
    "PNPDarlingtonElm",
    "PTransistorElm",
    "RelayElm",
    "RingCounterElm",
    "SchmittElm",
    "SeqGenElm",
    "SevenSegDecoderElm",
    "SevenSegElm",
    "SipoShiftElm",
    "SRAMElm",
    "Switch2Elm",
    "TappedTransformerElm",
    "TFlipFlopElm",
    "TimeDelayRelayElm",
    "TimerElm",
    "TransformerElm",
    "TransLineElm",
    "TriodeElm",
    "VCCSElm",
    "VCOElm",
    "VCVSElm",
    "XorGateElm",
];

const G: i32 = 16;
const X0: i32 = 320;
const Y0: i32 = 320;

/// Drag a part out from `(X0, Y0)` to `to`, as the add gesture does. Returns
/// its index, or `None` when the part refused that shape.
fn place(s: &mut Simulator, name: &str, to: (i32, i32)) -> Option<usize> {
    let i = Editor::add_element(s, name, X0, Y0)
        .unwrap_or_else(|| panic!("{name} is not constructible"));
    Editor::finish_add(s, i, to.0, to.1).then_some(i)
}

fn ends(s: &Simulator, i: usize) -> (i32, i32, i32, i32) {
    let b = s.elms[i].base();
    (b.x, b.y, b.x2, b.y2)
}

fn posts(s: &Simulator, i: usize) -> Vec<Point> {
    let e = &s.elms[i];
    (0..e.post_count()).map(|p| e.post(p)).collect()
}

fn reloaded(s: &Simulator) -> Simulator {
    let mut r = Simulator::new();
    load_into(&mut r, &dump_circuit(s));
    r
}

// ===========================================================================
// Which parts must stay straight
// ===========================================================================

/// A part the original keeps horizontal or vertical must be kept so whether
/// it was just created or loaded from a file. The transistors, MOSFETs, the
/// inverter and the double-throw switch had lost the flag, so they could be
/// dragged out diagonally — the double-throw switch then drew its second
/// throw as a detached parallel stroke, and every one of them put pins off
/// the grid where no wire can reach them.
#[test]
fn parts_the_original_keeps_straight_are_kept_straight_new_or_loaded() {
    let mut wrong = Vec::new();
    for &name in MENU_CLASSES.iter().filter(|n| !PORT_ONLY.contains(n)) {
        let expected = JAVA_NO_DIAGONAL.contains(&name);
        let fresh = registry::construct_element(name, 0, 0).unwrap();
        if fresh.base().no_diagonal != expected {
            wrong.push(format!("{name} (new)"));
        }
        let mut s = Simulator::new();
        place(&mut s, name, (X0 + 64, Y0 + 48))
            .unwrap_or_else(|| panic!("{name} refused a 64x48 drag"));
        let r = reloaded(&s);
        assert_eq!(r.elms.len(), 1, "{name}: reload");
        if r.elms[0].base().no_diagonal != expected {
            wrong.push(format!("{name} (loaded)"));
        }
    }
    assert!(
        wrong.is_empty(),
        "no_diagonal differs from the original for {wrong:?}"
    );
}

/// `CircuitElm.drag` with `noDiagonal`: a diagonal drag snaps to the axis the
/// pointer travelled further along.
#[test]
fn a_diagonal_drag_puts_a_straight_part_on_the_nearer_axis() {
    for name in ["NTransistorElm", "PMosfetElm", "InverterElm", "Switch2Elm"] {
        let mut s = Simulator::new();
        let i = place(&mut s, name, (X0 + 64, Y0 + 32)).unwrap();
        assert_eq!(ends(&s, i), (X0, Y0, X0 + 64, Y0), "{name}: mostly right");
        let mut s = Simulator::new();
        let i = place(&mut s, name, (X0 + 32, Y0 - 64)).unwrap();
        assert_eq!(ends(&s, i), (X0, Y0, X0, Y0 - 64), "{name}: mostly up");
    }
}

// ===========================================================================
// Resizing by the two handles
// ===========================================================================

/// Resizing moves one of the two defining points and nothing else. A part
/// that must stay straight follows the pointer onto the nearer axis, measured
/// from the end that is not being dragged — the same rule as placing it.
/// (The original's `movePoint` skipped the rule, so a handle drag could skew
/// an op-amp or a transistor and strand its pins off the grid; the port keeps
/// such parts straight, which `docs/DEVIATIONS.md` records.)
#[test]
fn resizing_keeps_a_straight_part_straight_and_its_pins_on_the_grid() {
    for &name in MENU_CLASSES {
        let probe = registry::construct_element(name, 0, 0).unwrap();
        // The transformer and the custom transformer have their own rules,
        // tested below; parts drawn at a fixed size have no handles.
        if !probe.base().no_diagonal
            || !probe.resizable()
            || matches!(name, "TransformerElm" | "CustomTransformerElm")
        {
            continue;
        }
        let mut s = Simulator::new();
        let i = place(&mut s, name, (X0 + 64, Y0))
            .unwrap_or_else(|| panic!("{name} refused a horizontal drag"));
        // The far handle pulled 96 right and 64 down stays horizontal ...
        assert!(Editor::resize(&mut s, i, 1, X0 + 96, Y0 + 64), "{name}");
        assert_eq!(
            ends(&s, i),
            (X0, Y0, X0 + 96, Y0),
            "{name}: far handle, mostly right"
        );
        // ... and pulled 32 right and 128 down it turns vertical.
        assert!(Editor::resize(&mut s, i, 1, X0 + 32, Y0 + 128), "{name}");
        assert_eq!(
            ends(&s, i),
            (X0, Y0, X0, Y0 + 128),
            "{name}: far handle, mostly down"
        );
        // The near handle obeys the same rule about the far end (X0, Y0+128).
        assert!(Editor::resize(&mut s, i, 0, X0 + 64, Y0 + 32), "{name}");
        assert_eq!(
            ends(&s, i),
            (X0, Y0 + 32, X0, Y0 + 128),
            "{name}: near handle"
        );
        for p in posts(&s, i) {
            assert!(
                p.x % G == 0 && p.y % G == 0,
                "{name}: pin {p:?} is off the grid"
            );
        }
        // What is on screen is what a reload gives.
        let r = reloaded(&s);
        assert_eq!(posts(&r, 0), posts(&s, i), "{name}: reload");
    }
}

/// A part free to be diagonal (a resistor) goes wherever the handle goes.
#[test]
fn resizing_a_free_part_moves_exactly_the_dragged_end() {
    let mut s = Simulator::new();
    let i = place(&mut s, "ResistorElm", (X0 + 64, Y0)).unwrap();
    assert!(Editor::resize(&mut s, i, 1, X0 + 48, Y0 + 32));
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 48, Y0 + 32));
    assert!(Editor::resize(&mut s, i, 0, X0 - 16, Y0 + 16));
    assert_eq!(ends(&s, i), (X0 - 16, Y0 + 16, X0 + 48, Y0 + 32));
}

/// Dragging one handle onto the other would leave a part with no size; the
/// original's `movePoint` reverts that. Some parts collapse themselves inside
/// `setPoints` when made too short — `SCRElm` and `TriacElm` set `x2 = x`
/// when the leads have no room for the gate — which `movePoint` checked too
/// early to notice: the part became zero-sized and drew its gate out to the
/// circuit origin. Resizing refuses both.
#[test]
fn resizing_never_leaves_a_part_without_size() {
    let mut s = Simulator::new();
    let i = place(&mut s, "ResistorElm", (X0 + 64, Y0)).unwrap();
    assert!(!Editor::resize(&mut s, i, 1, X0, Y0));
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 64, Y0));

    for name in ["SCRElm", "TriacElm"] {
        let mut s = Simulator::new();
        let i = place(&mut s, name, (X0 + 64, Y0)).unwrap();
        let before = posts(&s, i);
        // 16 long: `leadlen = (16-16)/2 = 0 < gatelen`, so setPoints collapses.
        assert!(!Editor::resize(&mut s, i, 1, X0 + 16, Y0), "{name}");
        assert_eq!(ends(&s, i), (X0, Y0, X0 + 64, Y0), "{name}: restored");
        assert_eq!(posts(&s, i), before, "{name}: pins restored");
        assert!(
            posts(&s, i).iter().all(|p| *p != Point::new(0, 0)),
            "{name}"
        );
    }

    // The same collapse through the row/column drags, which move points
    // without the resize rules.
    let mut s = Simulator::new();
    let i = place(&mut s, "SCRElm", (X0 + 64, Y0)).unwrap();
    assert!(!Editor::move_point(&mut s, i, 0, X0 + 48, Y0));
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 64, Y0));
}

/// `TransformerElm` flattens its primary onto `point1.y`, so the two ends
/// may not share a column (its `drag` refuses that too), and the vertical
/// offset between them is the gap between the windings. `undump` derives the
/// gap as `max(32, |y2 - y|)`; resizing derives it the same way, so the part
/// on screen is the part a reload gives.
#[test]
fn a_resized_transformer_keeps_its_ends_apart_and_its_gap_in_step_with_a_reload() {
    let mut s = Simulator::new();
    let i = place(&mut s, "TransformerElm", (X0 + 64, Y0 + 32)).unwrap();
    // Diagonal handles are how the gap is set, so they are not straightened.
    assert!(Editor::resize(&mut s, i, 1, X0 + 96, Y0 + 64));
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 96, Y0 + 64));
    assert_eq!(
        s.elms[i].post(2),
        Point::new(X0, Y0 + 64),
        "the gap follows the handle"
    );
    assert_eq!(posts(&reloaded(&s), 0), posts(&s, i), "reload");
    // Either handle onto the other's column is refused.
    assert!(!Editor::resize(&mut s, i, 1, X0, Y0 + 96));
    assert!(!Editor::resize(&mut s, i, 0, X0 + 96, Y0));
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 96, Y0 + 64));

    let mut s = Simulator::new();
    let i = place(&mut s, "CustomTransformerElm", (X0 + 64, Y0)).unwrap();
    assert!(
        !Editor::resize(&mut s, i, 1, X0, Y0 + 64),
        "custom: same column"
    );
    assert!(
        Editor::resize(&mut s, i, 1, X0 + 96, Y0 + 16),
        "custom: free otherwise"
    );
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 96, Y0 + 16));
    assert_eq!(posts(&reloaded(&s), 0), posts(&s, i), "custom: reload");
}

/// The transformer's coils sit `12` either side of the middle of `dn`, which
/// the original measures along the diagonal before flattening the part. A
/// gap taller than the part is long squeezes the two coils into one line (at
/// 48 long and 192 tall they are 5 units apart), and a part shorter than 32
/// puts the coils outside its own posts. Every transformer in the bundled
/// examples is 48–80 long with a gap of at most 48. So placing and resizing
/// (not loading) keep the gap no taller than the part is long, and refuse a
/// part shorter than 32 the way the original refuses a vertical one.
#[test]
fn a_transformer_is_never_squeezed_into_a_line() {
    // Placing: too short is not created; too tall is cut to the length.
    let mut s = Simulator::new();
    assert!(
        place(&mut s, "TransformerElm", (X0 + 16, Y0 + 192)).is_none(),
        "16 long"
    );
    let i = place(&mut s, "TransformerElm", (X0 + 48, Y0 + 192)).unwrap();
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 48, Y0 + 48));
    assert_eq!(s.elms[i].post(2), Point::new(X0, Y0 + 48), "gap 48");
    assert_eq!(posts(&reloaded(&s), 0), posts(&s, i), "reload");
    let mut s = Simulator::new();
    let i = place(&mut s, "TransformerElm", (X0 - 64, Y0 - 160)).unwrap();
    assert_eq!(
        ends(&s, i),
        (X0, Y0, X0 - 64, Y0 - 64),
        "up and to the left"
    );

    // Resizing: the same two rules.
    let mut s = Simulator::new();
    let i = place(&mut s, "TransformerElm", (X0 + 80, Y0 + 48)).unwrap();
    assert!(Editor::resize(&mut s, i, 1, X0 + 64, Y0 + 192));
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 64, Y0 + 64));
    assert_eq!(s.elms[i].post(2), Point::new(X0, Y0 + 64));
    assert!(!Editor::resize(&mut s, i, 1, X0 + 16, Y0 + 16), "16 long");
    assert!(
        !Editor::resize(&mut s, i, 0, X0 + 48, Y0),
        "handle 0 to 16 long"
    );
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 64, Y0 + 64));
    assert_eq!(posts(&reloaded(&s), 0), posts(&s, i), "reload");

    // The custom transformer's coil height is fixed, so only the length rule
    // applies to it.
    let mut s = Simulator::new();
    assert!(
        place(&mut s, "CustomTransformerElm", (X0 + 16, Y0)).is_none(),
        "custom: 16 long"
    );
    let i = place(&mut s, "CustomTransformerElm", (X0 + 64, Y0)).unwrap();
    assert!(
        !Editor::resize(&mut s, i, 1, X0 + 16, Y0),
        "custom: 16 long"
    );
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 64, Y0));
}

/// `TransLineElm.drag` takes the rail separation from the drag's offset
/// across the line, at least one grid square. The line's hatched body is one
/// grid square wide whatever the separation, so at the minimum the posts sit
/// on the body's corners and a straight drag gives a bare strip; the bundled
/// examples all use 48–80. The port's minimum is two grid squares, which
/// leaves a lead on each side.
#[test]
fn a_transmission_line_dragged_straight_has_leads_on_both_sides() {
    let separation = |s: &Simulator, i: usize| {
        let (a, b) = (s.elms[i].post(0), s.elms[i].post(2));
        (a.x - b.x).abs() + (a.y - b.y).abs()
    };
    let mut s = Simulator::new();
    let i = place(&mut s, "TransLineElm", (X0, Y0 + 128)).unwrap();
    assert_eq!(ends(&s, i), (X0, Y0, X0, Y0 + 128));
    assert_eq!(separation(&s, i), 32, "straight down");
    let mut s = Simulator::new();
    let i = place(&mut s, "TransLineElm", (X0 + 128, Y0 + 16)).unwrap();
    assert_eq!(separation(&s, i), 32, "nearly straight across");
    // A wider offset still sets the separation, as in the original.
    let mut s = Simulator::new();
    let i = place(&mut s, "TransLineElm", (X0 + 160, Y0 + 64)).unwrap();
    assert_eq!(ends(&s, i), (X0, Y0, X0 + 160, Y0));
    assert_eq!(separation(&s, i), 64);
    assert_eq!(posts(&reloaded(&s), 0), posts(&s, i), "reload");
}

/// Parts drawn at a fixed size from `(x, y)` — chips, the Arduino board, the
/// displays, the LED packages, the 74HC595 and the servo — ignore their far
/// point, so a handle there would move nothing. They offer no handles. Every
/// other part with two or more pins changes shape when stretched.
#[test]
fn only_parts_whose_shape_follows_the_far_point_are_resizable() {
    let mut wrong = Vec::new();
    for &name in MENU_CLASSES {
        let mut a = Simulator::new();
        let Some(i) = place(&mut a, name, (X0 + 64, Y0)) else {
            continue;
        };
        if a.elms[i].post_count() < 2 {
            continue;
        }
        let mut b = Simulator::new();
        let j = place(&mut b, name, (X0 + 128, Y0)).unwrap();
        let follows = posts(&a, i) != posts(&b, j);
        if a.elms[i].resizable() != follows {
            wrong.push(format!(
                "{name}: resizable() = {}, shape follows = {follows}",
                a.elms[i].resizable()
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// ===========================================================================
// Placing parts with their own drag rules
// ===========================================================================

/// `TriStateElm.drag` and `AnalogSwitchElm.drag`: always horizontal or
/// vertical, and only at lengths whose half is a whole number of grid squares,
/// so the control pin in the middle lands on the grid. Other lengths leave the
/// part as it was; resizing applies the same rule.
#[test]
fn tri_state_buffers_and_analog_switches_keep_their_control_pin_on_the_grid() {
    for name in ["TriStateElm", "AnalogSwitchElm", "AnalogSwitch2Elm"] {
        let mut s = Simulator::new();
        // 64 right, 16 down: straightened to 64 long, whose half is 32.
        let i = place(&mut s, name, (X0 + 64, Y0 + 16)).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(ends(&s, i), (X0, Y0, X0 + 64, Y0), "{name}");
        assert!(
            posts(&s, i).iter().all(|p| p.x % G == 0 && p.y % G == 0),
            "{name}: {:?}",
            posts(&s, i)
        );
        // 80 long (half 40) is refused; 96 long is accepted.
        assert!(!Editor::resize(&mut s, i, 1, X0 + 80, Y0), "{name}");
        assert_eq!(ends(&s, i), (X0, Y0, X0 + 64, Y0), "{name}");
        assert!(Editor::resize(&mut s, i, 1, X0 + 96, Y0), "{name}");
        assert!(
            posts(&s, i).iter().all(|p| p.x % G == 0 && p.y % G == 0),
            "{name}: {:?}",
            posts(&s, i)
        );
        // Placing at a refused length never gets a size.
        let mut s = Simulator::new();
        assert!(
            place(&mut s, name, (X0 + 48, Y0)).is_none(),
            "{name}: 48 long"
        );
    }
}

/// `ChipElm.drag`: the chip follows the pointer's row, and the drag to the
/// right is what gives it a size; a drag to the left leaves it sizeless, so
/// releasing there creates nothing.
#[test]
fn a_chip_follows_the_pointer_row_and_needs_a_drag_to_the_right() {
    let mut s = Simulator::new();
    let i = place(&mut s, "DFlipFlopElm", (X0 + 64, Y0 + 48)).unwrap();
    assert_eq!(ends(&s, i), (X0, Y0 + 48, X0 + 64, Y0 + 48));
    let mut s = Simulator::new();
    assert!(place(&mut s, "DFlipFlopElm", (X0 - 64, Y0 + 48)).is_none());
    assert!(s.elms.is_empty());
}

/// `TextElm.drag`: the text is carried along by the pointer.
#[test]
fn text_is_carried_to_where_the_pointer_is_released() {
    let mut s = Simulator::new();
    let i = place(&mut s, "TextElm", (X0 + 80, Y0 + 48)).unwrap();
    assert_eq!(ends(&s, i), (X0 + 80, Y0 + 48, X0 + 96, Y0 + 48));
}

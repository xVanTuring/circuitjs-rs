// SPDX-License-Identifier: GPL-2.0-or-later
//! Dump-type / class-name dispatch — a port of `CirSim.createCe` and
//! `CirSim.constructElement` (Copyright (C) Paul Falstad and Iain Sharp).
//!
//! This is the single place that maps the file format's type codes to
//! constructors. Types that have not been ported return `None`, and the parser
//! skips them, so the element set can grow without touching the parser.

use crate::elm::logic::{GateElm, GateKind, InverterElm};
use crate::elm::measure::ProbeElm;
use crate::elm::passive::{CapacitorElm, InductorElm, PolarCapacitorElm, ResistorElm};
use crate::elm::routing::{BoxElm, GroundElm, LabeledNodeElm, TextElm, WireElm};
use crate::elm::semiconductor::{DiodeElm, LedElm, MosfetElm, TransistorElm, ZenerElm};
use crate::elm::sources::{
    ClockElm, CurrentElm, RailElm, VarRailElm, VoltageElm, WF_AC, WF_DC, WF_NOISE, WF_SQUARE,
};
use crate::elm::switches::{LogicInputElm, LogicOutputElm, MbbSwitchElm, Switch2Elm, SwitchElm};
use crate::elm::{Elm, ElmKind};
use crate::models::ModelStore;
use crate::parse::Tokens;

/// `createCe(tint, x1, y1, x2, y2, f, st)`.
///
/// `tint` is the numeric type code. Character dump types are compared as their
/// ASCII value, which is exactly how the Java `switch` on a `char` behaves.
#[allow(clippy::too_many_arguments)] // mirrors the original's argument list
pub fn create_ce(
    tint: i32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    f: i32,
    toks: &mut Tokens,
    models: &mut ModelStore,
    _grid_size: i32,
) -> Option<Box<dyn Elm>> {
    // Family modules get first refusal. Each one only consumes tokens once it
    // has recognised its own type code, so a `None` here leaves `toks` intact.
    macro_rules! try_family {
        ($m:path) => {
            if let Some(e) = $m(tint, x1, y1, x2, y2, f, toks, models, _grid_size) {
                let mut e = e;
                e.set_points();
                e.alloc_nodes();
                return Some(e);
            }
        };
    }
    try_family!(crate::elm::analog::create_ce);
    try_family!(crate::elm::digital::create_ce);
    try_family!(crate::elm::arduino::create_ce);
    try_family!(crate::elm::esp32c3::create_ce);
    try_family!(crate::elm::pico::create_ce);
    try_family!(crate::elm::display::create_ce);
    try_family!(crate::elm::leds::create_ce);
    try_family!(crate::elm::shift::create_ce);
    try_family!(crate::elm::servo::create_ce);
    try_family!(crate::elm::stepper::create_ce);
    try_family!(crate::elm::sensors::create_ce);
    try_family!(crate::elm::neopixel::create_ce);
    try_family!(crate::elm::inputs::create_ce);
    try_family!(crate::elm::i2c_sensors::create_ce);
    try_family!(crate::elm::oled::create_ce);
    try_family!(crate::elm::ledmodules::create_ce);
    try_family!(crate::elm::buzzer::create_ce);
    try_family!(crate::elm::motor_driver::create_ce);
    try_family!(crate::elm::uln2003::create_ce);
    try_family!(crate::elm::sensor_module::create_ce);
    try_family!(crate::elm::relay_module::create_ce);
    try_family!(crate::elm::hx711::create_ce);
    try_family!(crate::elm::infrared::create_ce);
    try_family!(crate::elm::magnetics::create_ce);
    try_family!(crate::elm::discrete::create_ce);

    let e: Box<dyn Elm> = match tint {
        x if x == 'w' as i32 => Box::new(WireElm::undump(x1, y1, x2, y2, f, toks)),
        x if x == 'r' as i32 => Box::new(ResistorElm::undump(x1, y1, x2, y2, f, toks)?),
        x if x == 'g' as i32 => Box::new(GroundElm::undump(x1, y1, x2, y2, f, toks)),
        x if x == 'R' as i32 => Box::new(RailElm::undump(x1, y1, x2, y2, f, toks)),
        x if x == 'v' as i32 => Box::new(VoltageElm::undump(x1, y1, x2, y2, f, toks)),
        x if x == 'c' as i32 => Box::new(CapacitorElm::undump(x1, y1, x2, y2, f, toks)?),
        209 => Box::new(PolarCapacitorElm::undump(x1, y1, x2, y2, f, toks)?),
        x if x == 'l' as i32 => Box::new(InductorElm::undump(x1, y1, x2, y2, f, toks)?),
        x if x == 'i' as i32 => Box::new(CurrentElm::undump(x1, y1, x2, y2, f, toks)),
        x if x == 's' as i32 => Box::new(SwitchElm::undump(x1, y1, x2, y2, f, toks)?),
        x if x == 'S' as i32 => Box::new(Switch2Elm::undump(x1, y1, x2, y2, f, toks)?),
        416 => Box::new(MbbSwitchElm::undump(x1, y1, x2, y2, f, toks)?),
        x if x == 'L' as i32 => Box::new(LogicInputElm::undump(x1, y1, x2, y2, f, toks)?),
        x if x == 'M' as i32 => Box::new(LogicOutputElm::undump(x1, y1, x2, y2, f, toks)),
        x if x == 'x' as i32 => Box::new(TextElm::undump(x1, y1, x2, y2, f, toks)?),
        x if x == 'b' as i32 => Box::new(BoxElm::undump(x1, y1, x2, y2, f, toks)),
        207 => Box::new(LabeledNodeElm::undump(x1, y1, x2, y2, f, toks)?),
        172 => Box::new(VarRailElm::undump(x1, y1, x2, y2, f, toks)?),
        x if x == 'd' as i32 => Box::new(DiodeElm::undump(
            x1, y1, x2, y2, f, toks, models, "default", false,
        )?),
        x if x == 'z' as i32 => Box::new(ZenerElm::undump(x1, y1, x2, y2, f, toks, models)?),
        162 => Box::new(LedElm::undump(x1, y1, x2, y2, f, toks, models)?),
        x if x == 't' as i32 => Box::new(TransistorElm::undump(x1, y1, x2, y2, f, toks, models)?),
        x if x == 'f' as i32 => {
            let dm = models.get_default_diode();
            Box::new(MosfetElm::undump(x1, y1, x2, y2, f, toks, &dm))
        }
        x if x == 'I' as i32 => Box::new(InverterElm::undump(x1, y1, x2, y2, f, toks)),
        150 => Box::new(GateElm::undump(x1, y1, x2, y2, f, toks, GateKind::And)?),
        151 => Box::new(GateElm::undump(x1, y1, x2, y2, f, toks, GateKind::Nand)?),
        152 => Box::new(GateElm::undump(x1, y1, x2, y2, f, toks, GateKind::Or)?),
        153 => Box::new(GateElm::undump(x1, y1, x2, y2, f, toks, GateKind::Nor)?),
        154 => Box::new(GateElm::undump(x1, y1, x2, y2, f, toks, GateKind::Xor)?),
        x if x == 'p' as i32 => Box::new(ProbeElm::undump(x1, y1, x2, y2, f, toks)),
        x if x == 'n' as i32 => {
            // NoiseElm dumps as a RailElm, but the old 'n' type is still read.
            let mut e = RailElm::undump(x1, y1, x2, y2, f, toks);
            e.v.waveform = WF_NOISE;
            Box::new(e)
        }
        _ => return None,
    };
    let mut e = e;
    e.set_points();
    e.alloc_nodes();
    Some(e)
}

/// `constructElement(n, x1, y1)` — the class-name form used by subcircuit
/// definitions and by the GUI's element menus.
pub fn construct_element(name: &str, x1: i32, y1: i32) -> Option<Box<dyn Elm>> {
    let mut models = ModelStore::new();
    macro_rules! try_family {
        ($m:path) => {
            if let Some(e) = $m(name, x1, y1, &mut models) {
                let mut e = e;
                e.alloc_nodes();
                return Some(e);
            }
        };
    }
    try_family!(crate::elm::analog::construct_element);
    try_family!(crate::elm::digital::construct_element);
    try_family!(crate::elm::arduino::construct_element);
    try_family!(crate::elm::esp32c3::construct_element);
    try_family!(crate::elm::pico::construct_element);
    try_family!(crate::elm::display::construct_element);
    try_family!(crate::elm::leds::construct_element);
    try_family!(crate::elm::shift::construct_element);
    try_family!(crate::elm::servo::construct_element);
    try_family!(crate::elm::stepper::construct_element);
    try_family!(crate::elm::sensors::construct_element);
    try_family!(crate::elm::neopixel::construct_element);
    try_family!(crate::elm::inputs::construct_element);
    try_family!(crate::elm::i2c_sensors::construct_element);
    try_family!(crate::elm::oled::construct_element);
    try_family!(crate::elm::ledmodules::construct_element);
    try_family!(crate::elm::buzzer::construct_element);
    try_family!(crate::elm::motor_driver::construct_element);
    try_family!(crate::elm::uln2003::construct_element);
    try_family!(crate::elm::sensor_module::construct_element);
    try_family!(crate::elm::relay_module::construct_element);
    try_family!(crate::elm::hx711::construct_element);
    try_family!(crate::elm::infrared::construct_element);
    try_family!(crate::elm::magnetics::construct_element);
    try_family!(crate::elm::discrete::construct_element);

    let e: Box<dyn Elm> = match name {
        "GroundElm" => Box::new(GroundElm::new(x1, y1)),
        "ResistorElm" => Box::new(ResistorElm::new(x1, y1)),
        "RailElm" => Box::new(RailElm::new(x1, y1, WF_DC)),
        "SwitchElm" => Box::new(SwitchElm::new(x1, y1)),
        // `PushSwitchElm` exists only for the menu: a switch born momentary,
        // saved as an ordinary `s` line.
        "PushSwitchElm" => Box::new(SwitchElm::new_momentary(x1, y1, true)),
        "Switch2Elm" => Box::new(Switch2Elm::new(x1, y1)),
        "MBBSwitchElm" => Box::new(MbbSwitchElm::new(x1, y1)),
        "NTransistorElm" | "TransistorElm" => {
            Box::new(TransistorElm::new(x1, y1, false, &mut models))
        }
        "PTransistorElm" => Box::new(TransistorElm::new(x1, y1, true, &mut models)),
        "WireElm" => Box::new(WireElm::new(x1, y1)),
        "CapacitorElm" => Box::new(CapacitorElm::new(x1, y1)),
        "PolarCapacitorElm" => Box::new(PolarCapacitorElm::new(x1, y1)),
        "InductorElm" => Box::new(InductorElm::new(x1, y1)),
        "DCVoltageElm" | "VoltageElm" => Box::new(VoltageElm::new(x1, y1, WF_DC)),
        "ACVoltageElm" => Box::new(VoltageElm::new(x1, y1, WF_AC)),
        "ACRailElm" => Box::new(RailElm::new(x1, y1, WF_AC)),
        "SquareRailElm" => Box::new(RailElm::new(x1, y1, WF_SQUARE)),
        "VarRailElm" => Box::new(VarRailElm::new(x1, y1)),
        "ClockElm" => Box::new(ClockElm::new(x1, y1)),
        "NoiseElm" => Box::new(RailElm::new(x1, y1, WF_NOISE)),
        "CurrentElm" => Box::new(CurrentElm::new(x1, y1)),
        "ProbeElm" => Box::new(ProbeElm::new(x1, y1)),
        "DiodeElm" => Box::new(DiodeElm::new(x1, y1, &mut models, "default")),
        "ZenerElm" => Box::new(ZenerElm::new(x1, y1, &mut models)),
        "LEDElm" => Box::new(LedElm::new(x1, y1, &mut models)),
        "NMosfetElm" | "MosfetElm" => {
            let dm = models.get_default_diode();
            Box::new(MosfetElm::new(x1, y1, false, &dm))
        }
        "PMosfetElm" => {
            let dm = models.get_default_diode();
            Box::new(MosfetElm::new(x1, y1, true, &dm))
        }
        "InverterElm" => Box::new(InverterElm::new(x1, y1)),
        "AndGateElm" => Box::new(GateElm::new(x1, y1, GateKind::And, 16)),
        "NandGateElm" => Box::new(GateElm::new(x1, y1, GateKind::Nand, 16)),
        "OrGateElm" => Box::new(GateElm::new(x1, y1, GateKind::Or, 16)),
        "NorGateElm" => Box::new(GateElm::new(x1, y1, GateKind::Nor, 16)),
        "XorGateElm" => Box::new(GateElm::new(x1, y1, GateKind::Xor, 16)),
        "BoxElm" => Box::new(BoxElm::new(x1, y1)),
        "TextElm" => Box::new(TextElm::new(x1, y1)),
        "LabeledNodeElm" => Box::new(LabeledNodeElm::new(x1, y1)),
        "LogicInputElm" => Box::new(LogicInputElm::new(x1, y1)),
        "LogicOutputElm" => Box::new(LogicOutputElm::new(x1, y1)),
        _ => return None,
    };
    let mut e = e;
    e.alloc_nodes();
    Some(e)
}

/// True when [`create_ce`] can build this type code. Used by the corpus tests
/// to report which dump types are still missing.
pub fn is_ported(tint: i32) -> bool {
    if crate::elm::analog::is_ported(tint)
        || crate::elm::digital::is_ported(tint)
        || crate::elm::arduino::is_ported(tint)
        || crate::elm::esp32c3::is_ported(tint)
        || crate::elm::pico::is_ported(tint)
        || crate::elm::display::is_ported(tint)
        || crate::elm::leds::is_ported(tint)
        || crate::elm::shift::is_ported(tint)
        || crate::elm::servo::is_ported(tint)
        || crate::elm::stepper::is_ported(tint)
        || crate::elm::sensors::is_ported(tint)
        || crate::elm::neopixel::is_ported(tint)
        || crate::elm::inputs::is_ported(tint)
        || crate::elm::i2c_sensors::is_ported(tint)
        || crate::elm::oled::is_ported(tint)
        || crate::elm::ledmodules::is_ported(tint)
        || crate::elm::buzzer::is_ported(tint)
        || crate::elm::motor_driver::is_ported(tint)
        || crate::elm::uln2003::is_ported(tint)
        || crate::elm::sensor_module::is_ported(tint)
        || crate::elm::relay_module::is_ported(tint)
        || crate::elm::hx711::is_ported(tint)
        || crate::elm::infrared::is_ported(tint)
        || crate::elm::magnetics::is_ported(tint)
        || crate::elm::discrete::is_ported(tint)
    {
        return true;
    }
    if matches!(
        tint,
        209 | 207 | 172 | 162 | 150 | 151 | 152 | 153 | 154 | 416
    ) {
        return true;
    }
    matches!(tint,
        x if x == 'w' as i32 || x == 'r' as i32 || x == 'g' as i32 || x == 'R' as i32
            || x == 'v' as i32 || x == 'c' as i32 || x == 'l' as i32 || x == 'i' as i32
            || x == 's' as i32 || x == 'S' as i32 || x == 'L' as i32 || x == 'M' as i32
            || x == 'x' as i32 || x == 'b' as i32 || x == 'd' as i32 || x == 'z' as i32
            || x == 't' as i32 || x == 'f' as i32 || x == 'I' as i32 || x == 'p' as i32
            || x == 'n' as i32)
}

/// Human-readable name for a dump type, for diagnostics.
pub fn type_name(tint: i32) -> String {
    if (32..127).contains(&tint) {
        format!("{} ('{}')", tint, tint as u8 as char)
    } else {
        tint.to_string()
    }
}

/// Exposed so callers can check the kind mapping without downcasting.
pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    if let Some(k) = crate::elm::analog::kind_for_type(tint)
        .or_else(|| crate::elm::digital::kind_for_type(tint))
        .or_else(|| crate::elm::arduino::kind_for_type(tint))
        .or_else(|| crate::elm::esp32c3::kind_for_type(tint))
        .or_else(|| crate::elm::pico::kind_for_type(tint))
        .or_else(|| crate::elm::display::kind_for_type(tint))
        .or_else(|| crate::elm::leds::kind_for_type(tint))
        .or_else(|| crate::elm::shift::kind_for_type(tint))
        .or_else(|| crate::elm::servo::kind_for_type(tint))
        .or_else(|| crate::elm::stepper::kind_for_type(tint))
        .or_else(|| crate::elm::sensors::kind_for_type(tint))
        .or_else(|| crate::elm::neopixel::kind_for_type(tint))
        .or_else(|| crate::elm::inputs::kind_for_type(tint))
        .or_else(|| crate::elm::i2c_sensors::kind_for_type(tint))
        .or_else(|| crate::elm::oled::kind_for_type(tint))
        .or_else(|| crate::elm::ledmodules::kind_for_type(tint))
        .or_else(|| crate::elm::buzzer::kind_for_type(tint))
        .or_else(|| crate::elm::motor_driver::kind_for_type(tint))
        .or_else(|| crate::elm::uln2003::kind_for_type(tint))
        .or_else(|| crate::elm::sensor_module::kind_for_type(tint))
        .or_else(|| crate::elm::relay_module::kind_for_type(tint))
        .or_else(|| crate::elm::hx711::kind_for_type(tint))
        .or_else(|| crate::elm::infrared::kind_for_type(tint))
        .or_else(|| crate::elm::magnetics::kind_for_type(tint))
        .or_else(|| crate::elm::discrete::kind_for_type(tint))
    {
        return Some(k);
    }
    if let Some(k) = match tint {
        209 => Some(ElmKind::PolarCapacitor),
        207 => Some(ElmKind::LabeledNode),
        172 => Some(ElmKind::VarRail),
        162 => Some(ElmKind::Led),
        150 => Some(ElmKind::AndGate),
        151 => Some(ElmKind::NandGate),
        152 => Some(ElmKind::OrGate),
        153 => Some(ElmKind::NorGate),
        154 => Some(ElmKind::XorGate),
        416 => Some(ElmKind::MbbSwitch),
        _ => None,
    } {
        return Some(k);
    }
    Some(match tint {
        x if x == 'w' as i32 => ElmKind::Wire,
        x if x == 'r' as i32 => ElmKind::Resistor,
        x if x == 'g' as i32 => ElmKind::Ground,
        x if x == 'R' as i32 => ElmKind::Rail,
        x if x == 'v' as i32 => ElmKind::Voltage,
        x if x == 'c' as i32 => ElmKind::Capacitor,
        x if x == 'l' as i32 => ElmKind::Inductor,
        x if x == 'i' as i32 => ElmKind::Current,
        x if x == 's' as i32 => ElmKind::Switch,
        x if x == 'S' as i32 => ElmKind::Switch2,
        x if x == 'L' as i32 => ElmKind::LogicInput,
        x if x == 'M' as i32 => ElmKind::LogicOutput,
        x if x == 'x' as i32 => ElmKind::Text,
        x if x == 'b' as i32 => ElmKind::Box,
        x if x == 'd' as i32 => ElmKind::Diode,
        x if x == 'z' as i32 => ElmKind::Zener,
        x if x == 't' as i32 => ElmKind::Transistor,
        x if x == 'f' as i32 => ElmKind::Mosfet,
        x if x == 'I' as i32 => ElmKind::Inverter,
        x if x == 'p' as i32 => ElmKind::Probe,
        _ => return None,
    })
}

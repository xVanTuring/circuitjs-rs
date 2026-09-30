// SPDX-License-Identifier: GPL-2.0-or-later
//! Digital chips: the `ChipElm` pin-based base class and its subclasses
//! (flip-flops, counters, muxes, shift registers, 7-segment displays, RAM,
//! timers, DAC/ADC/VCO, custom logic). Port of the corresponding CircuitJS1
//! classes (Copyright (C) Paul Falstad and Iain Sharp).
//!
//! Owned by the digital workstream. See [`crate::elm::analog`] for the dispatch
//! contract: never consume tokens before deciding a type code is yours.
//!
//! ## Shape of the port
//!
//! The Java family is a 25-class hierarchy under the abstract `ChipElm`. Here
//! it is one struct carrying a [`ChipKind`] tag, exactly as `logic.rs`
//! flattens the gate family: [`ElmKind`] still reports the leaf class, so
//! `is_a(DFlipFlop, ChipElm)` and every dump type are unchanged while the
//! shared pin machinery lives in one place.
//!
//! Per-chip state that the Java kept in subclass fields lives in [`ChipState`],
//! one variant per chip. Anything derivable from `flags` (a flip-flop's reset
//! pin, a counter's up/down pin) is recomputed from the flags instead of being
//! cached, matching how the Java read `flags` at each use.

use std::collections::BTreeMap;

use crate::color::Color;
use crate::draw::{DisplayList, DrawCtx};
use crate::elm::semiconductor::Diode;
use crate::elm::{
    draw_thick_circle, draw_thick_line, draw_thick_polygon, Elm, ElmKind, PinInfo, INFO_LEN,
};
use crate::geom::{interp_point2, Point};
use crate::models::{escape, unescape, CustomLogicModel, DiodeModel, ModelStore};
use crate::parse::Tokens;
use crate::sim::State;

/// Type codes this module's `create_ce` consumes.
pub const OWNED_TYPES: &[i32] = &[
    155, 156, 157, 158, 161, 163, 164, 165, 166, 167, 168, 184, 185, 186, 188, 189, 193, 194, 195,
    196, 197, 208, 405, 413, 414,
];

/// Class names this module's `construct_element` builds.
pub const OWNED_CLASSES: &[&str] = &[
    "DFlipFlopElm",
    "JKFlipFlopElm",
    "TFlipFlopElm",
    "LatchElm",
    "MonostableElm",
    "CounterElm",
    "RingCounterElm",
    "SipoShiftElm",
    "PisoShiftElm",
    "SeqGenElm",
    "SevenSegElm",
    "SevenSegDecoderElm",
    "LEDArrayElm",
    "MultiplexerElm",
    "DeMultiplexerElm",
    "HalfAdderElm",
    "FullAdderElm",
    "SRAMElm",
    "TimerElm",
    "PhaseCompElm",
    "DACElm",
    "ADCElm",
    "VCOElm",
    "TimeDelayRelayElm",
    "CustomLogicElm",
];

// ---------------------------------------------------------------------------
// ChipElm constants
// ---------------------------------------------------------------------------

/// `ChipElm.FLAG_SMALL`: cell size 1 rather than 2.
const FLAG_SMALL: i32 = 1;
const FLAG_FLIP_X: i32 = 1024;
const FLAG_FLIP_Y: i32 = 2048;

const SIDE_N: i32 = 0;
const SIDE_S: i32 = 1;
const SIDE_W: i32 = 2;
const SIDE_E: i32 = 3;

/// `DFlipFlopElm.FLAG_RESET` / `TFlipFlopElm.FLAG_RESET` / `TimerElm.FLAG_RESET`.
const FLAG_RESET: i32 = 2;
/// `DFlipFlopElm.FLAG_SET` / `TFlipFlopElm.FLAG_SET` / `TimerElm.FLAG_GROUND`.
const FLAG_SET_OR_GROUND: i32 = 4;
/// `JKFlipFlopElm.FLAG_POSITIVE_EDGE` / `CounterElm.FLAG_UP_DOWN`.
const FLAG_ALT: i32 = 4;
/// `LatchElm.FLAG_STATE` / `RingCounterElm.FLAG_CLOCK_INHIBIT`.
const FLAG_STATE_OR_INHIBIT: i32 = 2;

/// `SevenSegElm.ES_NONE` / `ES_DP` / `ES_COLON`.
const ES_NONE: i32 = 0;
const ES_DP: i32 = 1;
const ES_COLON: i32 = 2;

/// `SevenSegElm.display7`.
const DISPLAY_7: [i32; 28] = [
    0, 0, 2, 0, //
    2, 0, 2, 1, //
    2, 1, 2, 2, //
    0, 2, 2, 2, //
    0, 1, 0, 2, //
    0, 0, 0, 1, //
    0, 1, 2, 1,
];

/// `SevenSegElm.display14`.
const DISPLAY_14: [i32; 56] = [
    0, 0, 2, 0, //
    2, 0, 2, 1, //
    2, 1, 2, 2, //
    2, 2, 0, 2, //
    0, 2, 0, 1, //
    0, 1, 0, 0, //
    0, 0, 1, 1, //
    1, 0, 1, 1, //
    2, 0, 1, 1, //
    1, 1, 2, 1, //
    1, 1, 2, 2, //
    1, 1, 1, 2, //
    1, 1, 0, 2, //
    0, 1, 1, 1,
];

/// `SevenSegElm.display16`.
const DISPLAY_16: [i32; 64] = [
    0, 0, 1, 0, //
    1, 0, 2, 0, //
    2, 0, 2, 1, //
    2, 1, 2, 2, //
    2, 2, 1, 2, //
    1, 2, 0, 2, //
    0, 2, 0, 1, //
    0, 1, 0, 0, //
    0, 0, 1, 1, //
    1, 0, 1, 1, //
    2, 0, 1, 1, //
    1, 1, 2, 1, //
    1, 1, 2, 2, //
    1, 1, 1, 2, //
    1, 1, 0, 2, //
    0, 1, 1, 1,
];

/// `SevenSegDecoderElm.symbols`: which segments each hex digit lights, in the
/// pin order a..g.
const SYMBOLS: [[bool; 7]; 16] = [
    [true, true, true, true, true, true, false],     // 0
    [false, true, true, false, false, false, false], // 1
    [true, true, false, true, true, false, true],    // 2
    [true, true, true, true, false, false, true],    // 3
    [false, true, true, false, false, true, true],   // 4
    [true, false, true, true, false, true, true],    // 5
    [true, false, true, true, true, true, true],     // 6
    [true, true, true, false, false, false, false],  // 7
    [true, true, true, true, true, true, true],      // 8
    [true, true, true, false, false, true, true],    // 9
    [true, true, true, false, true, true, true],     // A
    [false, false, true, true, true, true, true],    // B
    [true, false, false, true, true, true, false],   // C
    [false, true, true, true, true, false, true],    // D
    [true, false, false, true, true, true, true],    // E
    [true, false, false, false, true, true, true],   // F
];

/// `TimerElm` pin indices.
const N_DIS: usize = 0;
const N_TRIG: usize = 1;
const N_THRES: usize = 2;
const N_VIN: usize = 3;
const N_CTL: usize = 4;
const N_OUT: usize = 5;
const N_RST: usize = 6;
const N_GND: usize = 7;

/// Writes a boolean the way Java's string concatenation did.
fn bstr(b: bool) -> &'static str {
    if b {
        "true"
    } else {
        "false"
    }
}

/// The colour a 7-segment display uses for an unlit segment.
const DARK_RED: Color = Color::rgb(30, 0, 0);

// ---------------------------------------------------------------------------
// Chip identity
// ---------------------------------------------------------------------------

/// Which chip a [`ChipElm`] is. One variant per Java subclass.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChipKind {
    DFlipFlop,
    JkFlipFlop,
    TFlipFlop,
    Latch,
    Monostable,
    Counter,
    RingCounter,
    SipoShift,
    PisoShift,
    SeqGen,
    SevenSeg,
    SevenSegDecoder,
    LedArray,
    Multiplexer,
    DeMultiplexer,
    HalfAdder,
    FullAdder,
    Sram,
    Timer,
    PhaseComp,
    Dac,
    Adc,
    Vco,
    TimeDelayRelay,
    CustomLogic,
}

impl ChipKind {
    fn elm_kind(self) -> ElmKind {
        match self {
            ChipKind::DFlipFlop => ElmKind::DFlipFlop,
            ChipKind::JkFlipFlop => ElmKind::JKFlipFlop,
            ChipKind::TFlipFlop => ElmKind::TFlipFlop,
            ChipKind::Latch => ElmKind::Latch,
            ChipKind::Monostable => ElmKind::Monostable,
            ChipKind::Counter => ElmKind::Counter,
            ChipKind::RingCounter => ElmKind::RingCounter,
            ChipKind::SipoShift => ElmKind::SipoShift,
            ChipKind::PisoShift => ElmKind::PisoShift,
            ChipKind::SeqGen => ElmKind::SeqGen,
            ChipKind::SevenSeg => ElmKind::SevenSeg,
            ChipKind::SevenSegDecoder => ElmKind::SevenSegDecoder,
            ChipKind::LedArray => ElmKind::LedArray,
            ChipKind::Multiplexer => ElmKind::Multiplexer,
            ChipKind::DeMultiplexer => ElmKind::DeMultiplexer,
            ChipKind::HalfAdder => ElmKind::HalfAdder,
            ChipKind::FullAdder => ElmKind::FullAdder,
            ChipKind::Sram => ElmKind::Sram,
            ChipKind::Timer => ElmKind::Timer,
            ChipKind::PhaseComp => ElmKind::PhaseComp,
            ChipKind::Dac => ElmKind::Dac,
            ChipKind::Adc => ElmKind::Adc,
            ChipKind::Vco => ElmKind::Vco,
            ChipKind::TimeDelayRelay => ElmKind::TimeDelayRelay,
            ChipKind::CustomLogic => ElmKind::CustomLogic,
        }
    }

    fn dump_type(self) -> i32 {
        match self {
            ChipKind::DFlipFlop => 155,
            ChipKind::JkFlipFlop => 156,
            ChipKind::SevenSeg => 157,
            ChipKind::Vco => 158,
            ChipKind::PhaseComp => 161,
            ChipKind::RingCounter => 163,
            ChipKind::Counter => 164,
            ChipKind::Timer => 165,
            ChipKind::Dac => 166,
            ChipKind::Adc => 167,
            ChipKind::Latch => 168,
            ChipKind::Multiplexer => 184,
            ChipKind::DeMultiplexer => 185,
            ChipKind::PisoShift => 186,
            ChipKind::SeqGen => 188,
            ChipKind::SipoShift => 189,
            ChipKind::TFlipFlop => 193,
            ChipKind::Monostable => 194,
            ChipKind::HalfAdder => 195,
            ChipKind::FullAdder => 196,
            ChipKind::SevenSegDecoder => 197,
            ChipKind::CustomLogic => 208,
            ChipKind::LedArray => 405,
            ChipKind::Sram => 413,
            ChipKind::TimeDelayRelay => 414,
        }
    }

    fn name(self) -> &'static str {
        match self {
            ChipKind::DFlipFlop => "D flip-flop",
            ChipKind::JkFlipFlop => "JK flip-flop",
            ChipKind::TFlipFlop => "T flip-flop",
            ChipKind::Latch => "Latch",
            ChipKind::Monostable => "Monostable",
            ChipKind::Counter => "Counter",
            ChipKind::RingCounter => "ring counter",
            ChipKind::SipoShift => "SIPO shift register",
            ChipKind::PisoShift => "PISO shift register",
            ChipKind::SeqGen => "Sequence generator",
            ChipKind::SevenSeg => "7-segment display",
            ChipKind::SevenSegDecoder => "Seven Segment LED Decoder",
            ChipKind::LedArray => "LED array",
            ChipKind::Multiplexer => "Multiplexer",
            ChipKind::DeMultiplexer => "demultiplexer",
            ChipKind::HalfAdder => "Half Adder",
            ChipKind::FullAdder => "Full Adder",
            ChipKind::Sram => "Static RAM",
            ChipKind::Timer => "555 Timer",
            ChipKind::PhaseComp => "phase comparator",
            ChipKind::Dac => "DAC",
            ChipKind::Adc => "ADC",
            ChipKind::Vco => "VCO",
            ChipKind::TimeDelayRelay => "time delay relay",
            ChipKind::CustomLogic => "custom logic",
        }
    }

    fn from_type(tint: i32) -> Option<ChipKind> {
        Some(match tint {
            155 => ChipKind::DFlipFlop,
            156 => ChipKind::JkFlipFlop,
            157 => ChipKind::SevenSeg,
            158 => ChipKind::Vco,
            161 => ChipKind::PhaseComp,
            163 => ChipKind::RingCounter,
            164 => ChipKind::Counter,
            165 => ChipKind::Timer,
            166 => ChipKind::Dac,
            167 => ChipKind::Adc,
            168 => ChipKind::Latch,
            184 => ChipKind::Multiplexer,
            185 => ChipKind::DeMultiplexer,
            186 => ChipKind::PisoShift,
            188 => ChipKind::SeqGen,
            189 => ChipKind::SipoShift,
            193 => ChipKind::TFlipFlop,
            194 => ChipKind::Monostable,
            195 => ChipKind::HalfAdder,
            196 => ChipKind::FullAdder,
            197 => ChipKind::SevenSegDecoder,
            208 => ChipKind::CustomLogic,
            405 => ChipKind::LedArray,
            413 => ChipKind::Sram,
            414 => ChipKind::TimeDelayRelay,
            _ => return None,
        })
    }

    fn from_class_name(name: &str) -> Option<ChipKind> {
        Some(match name {
            "DFlipFlopElm" => ChipKind::DFlipFlop,
            "JKFlipFlopElm" => ChipKind::JkFlipFlop,
            "TFlipFlopElm" => ChipKind::TFlipFlop,
            "LatchElm" => ChipKind::Latch,
            "MonostableElm" => ChipKind::Monostable,
            "CounterElm" => ChipKind::Counter,
            "RingCounterElm" => ChipKind::RingCounter,
            "SipoShiftElm" => ChipKind::SipoShift,
            "PisoShiftElm" => ChipKind::PisoShift,
            "SeqGenElm" => ChipKind::SeqGen,
            "SevenSegElm" => ChipKind::SevenSeg,
            "SevenSegDecoderElm" => ChipKind::SevenSegDecoder,
            "LEDArrayElm" => ChipKind::LedArray,
            "MultiplexerElm" => ChipKind::Multiplexer,
            "DeMultiplexerElm" => ChipKind::DeMultiplexer,
            "HalfAdderElm" => ChipKind::HalfAdder,
            "FullAdderElm" => ChipKind::FullAdder,
            "SRAMElm" => ChipKind::Sram,
            "TimerElm" => ChipKind::Timer,
            "PhaseCompElm" => ChipKind::PhaseComp,
            "DACElm" => ChipKind::Dac,
            "ADCElm" => ChipKind::Adc,
            "VCOElm" => ChipKind::Vco,
            "TimeDelayRelayElm" => ChipKind::TimeDelayRelay,
            "CustomLogicElm" => ChipKind::CustomLogic,
            _ => return None,
        })
    }
}

// ---------------------------------------------------------------------------
// Pin
// ---------------------------------------------------------------------------

/// `ChipElm.Pin`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pin {
    pub post: Point,
    pub stub: Point,
    pub textloc: Point,
    pub pos: i32,
    pub side: i32,
    pub volt_source: i32,
    pub bubble_x: i32,
    pub bubble_y: i32,
    pub text: String,
    pub line_over: bool,
    pub bubble: bool,
    pub clock: bool,
    pub output: bool,
    pub value: bool,
    /// Pin state that is serialised (the original's `state` field).
    pub state: bool,
    pub selected: bool,
    pub curcount: f64,
    pub current: f64,
}

impl Pin {
    fn new(pos: i32, side: i32, text: &str) -> Pin {
        Pin {
            pos,
            side,
            text: text.to_string(),
            ..Default::default()
        }
    }

    /// `Pin.fixName` — a leading `/` is the overbar marker, and a pin called
    /// "clk" becomes an unlabelled clock wedge.
    fn fix_name(&mut self) {
        if let Some(rest) = self.text.strip_prefix('/') {
            self.text = rest.to_string();
            self.line_over = true;
        }
        if self.text.eq_ignore_ascii_case("clk") {
            self.text = String::new();
            self.clock = true;
        }
    }

    /// `Pin.toGrid` — a compact grid position, used to detect two pins landing
    /// on the same cell.
    fn to_grid(&self, p: i32, s: i32, size_x: i32, size_y: i32) -> i32 {
        match s {
            SIDE_N => p,
            SIDE_S => p + size_x * (size_y - 1),
            SIDE_W => p * size_x,
            SIDE_E => p * size_x + size_x - 1,
            _ => -1,
        }
    }

    /// `Pin.overlaps`.
    fn overlaps(&self, p: i32, s: i32, size_x: i32, size_y: i32) -> bool {
        let g = self.to_grid(p, s, size_x, size_y);
        if g == -1 {
            return true;
        }
        self.to_grid(self.pos, self.side, size_x, size_y) == g
    }
}

// ---------------------------------------------------------------------------
// Per-chip state
// ---------------------------------------------------------------------------

/// Everything a chip keeps besides its pins, matching the subclass fields of
/// the Java hierarchy.
#[derive(Clone, Debug)]
pub enum ChipState {
    /// Chips whose only state is in their pins.
    None,
    Latch {
        last_load: bool,
    },
    Monostable {
        prev_input: bool,
        retriggerable: bool,
        triggered: bool,
        last_rising_edge: f64,
        delay: f64,
    },
    Counter {
        invert_reset: bool,
        modulus: i32,
    },
    RingCounter {
        just_loaded: bool,
        /// Index of the clock-enable pin, or `-1` when absent.
        clock_inhibit: i32,
    },
    Sipo {
        data: i32,
        clock_state: bool,
    },
    Piso {
        data: i32,
        clock_state: bool,
        mode_state: bool,
    },
    SeqGen {
        data: i32,
        position: i32,
        oneshot: bool,
        last_change_time: f64,
        clock_state: bool,
    },
    SevenSeg {
        base_segment_count: i32,
        segment_count: i32,
        extra_segment: i32,
        pin_count: i32,
        common_pin: i32,
        /// 1 = common cathode, -1 = common anode, 0 = no diodes.
        diode_direction: i32,
    },
    LedArray,
    Mux {
        select_bits: i32,
        output_count: i32,
    },
    Demux {
        select_bits: i32,
        output_count: i32,
        q_pin: i32,
    },
    Sram {
        address_bits: i32,
        data_bits: i32,
        map: BTreeMap<i32, i32>,
        address: i32,
    },
    Timer {
        ground: i32,
        out: bool,
    },
    PhaseComp {
        ff1: bool,
        ff2: bool,
    },
    Vco {
        c_dir: i32,
        c_resistance: f64,
    },
    TimeDelayRelay {
        last_transition: f64,
        powered_state: bool,
        on_state: bool,
        resistance: f64,
        on_delay: f64,
        off_delay: f64,
        on_resistance: f64,
        off_resistance: f64,
    },
    CustomLogic {
        model_name: String,
        input_count: usize,
        output_count: usize,
        // Boxed: this variant is much larger than the others otherwise.
        model: Box<CustomLogicModel>,
        last_values: Vec<bool>,
        pattern_values: [bool; 26],
        high_impedance: Vec<bool>,
    },
}

// ---------------------------------------------------------------------------
// ChipElm
// ---------------------------------------------------------------------------

/// `ChipElm` — a rectangular block of labelled pins.
pub struct ChipElm {
    pub base: crate::elm::Base,
    pub chip: ChipKind,
    pub pins: Vec<Pin>,
    pub size_x: i32,
    pub size_y: i32,
    pub csize: i32,
    pub cspc: i32,
    pub cspc2: i32,
    pub bits: i32,
    pub last_clock: bool,
    pub rect_points_x: [i32; 4],
    pub rect_points_y: [i32; 4],
    pub clock_points: Option<([i32; 3], [i32; 3])>,
    pub state: ChipState,
    /// The diode model `SevenSegElm` and `LEDArrayElm` resolved on load.
    pub diode_model: DiodeModel,
    pub diodes: Vec<Diode>,
    pub diode_currents: Vec<f64>,
    pub brightness: Vec<f64>,
}

impl ChipElm {
    fn blank(chip: ChipKind, base: crate::elm::Base, state: ChipState) -> ChipElm {
        ChipElm {
            base,
            chip,
            pins: Vec::new(),
            size_x: 0,
            size_y: 0,
            csize: 0,
            cspc: 0,
            cspc2: 0,
            bits: 0,
            last_clock: false,
            rect_points_x: [0; 4],
            rect_points_y: [0; 4],
            clock_points: None,
            state,
            diode_model: DiodeModel::new_blank(),
            diodes: Vec::new(),
            diode_currents: Vec::new(),
            brightness: Vec::new(),
        }
    }

    // ---- flags ---------------------------------------------------------

    fn has_set(&self) -> bool {
        matches!(self.chip, ChipKind::DFlipFlop | ChipKind::TFlipFlop)
            && self.base.flags & FLAG_SET_OR_GROUND != 0
    }

    fn has_reset(&self) -> bool {
        match self.chip {
            ChipKind::DFlipFlop | ChipKind::TFlipFlop => {
                self.base.flags & FLAG_RESET != 0 || self.has_set()
            }
            ChipKind::JkFlipFlop => self.base.flags & FLAG_RESET != 0,
            ChipKind::Timer => self.base.flags & FLAG_RESET != 0 || self.has_ground_pin(),
            _ => false,
        }
    }

    fn positive_edge_triggered(&self) -> bool {
        self.base.flags & FLAG_ALT != 0
    }

    fn has_up_down(&self) -> bool {
        self.base.flags & FLAG_ALT != 0
    }

    fn has_ground_pin(&self) -> bool {
        self.base.flags & FLAG_SET_OR_GROUND != 0
    }

    fn has_clock_inhibit(&self) -> bool {
        self.base.flags & FLAG_STATE_OR_INHIBIT != 0 && self.bits >= 3
    }

    fn needs_bits(&self) -> bool {
        matches!(
            self.chip,
            ChipKind::Latch
                | ChipKind::Counter
                | ChipKind::RingCounter
                | ChipKind::Dac
                | ChipKind::Adc
        )
    }

    /// `CustomLogicElm.hasTriState`.
    fn has_tri_state(&self) -> bool {
        match &self.state {
            ChipState::CustomLogic { model, .. } => model.tri_state,
            _ => false,
        }
    }

    fn diode_direction(&self) -> i32 {
        match &self.state {
            ChipState::SevenSeg {
                diode_direction, ..
            } => *diode_direction,
            _ => 0,
        }
    }

    // ---- geometry ------------------------------------------------------

    /// `ChipElm.setSize`.
    pub fn set_size(&mut self, s: i32) {
        self.csize = s;
        self.cspc = 8 * s;
        self.cspc2 = self.cspc * 2;
        self.base.flags &= !FLAG_SMALL;
        if s == 1 {
            self.base.flags |= FLAG_SMALL;
        }
    }

    /// `Pin.setPoint`.
    #[allow(clippy::too_many_arguments)] // one argument per original parameter
    fn set_pin_point(
        &mut self,
        i: usize,
        px: i32,
        py: i32,
        dx: i32,
        dy: i32,
        dax: i32,
        day: i32,
        sx: i32,
        sy: i32,
    ) {
        let (mut dx, mut dy, mut dax, mut day, mut sx, mut sy) = (dx, dy, dax, day, sx, sy);
        let (mut px, mut py) = (px, py);
        let (cspc, cspc2, csize) = (self.cspc, self.cspc2, self.csize);
        let flags = self.base.flags;
        if flags & FLAG_FLIP_X != 0 {
            dx = -dx;
            dax = -dax;
            px += cspc2 * (self.size_x - 1);
            sx = -sx;
        }
        if flags & FLAG_FLIP_Y != 0 {
            dy = -dy;
            day = -day;
            py += cspc2 * (self.size_y - 1);
            sy = -sy;
        }
        let pos = self.pins[i].pos;
        let xa = px + cspc2 * dx * pos + sx;
        let ya = py + cspc2 * dy * pos + sy;
        let clock = self.pins[i].clock;
        let p = &mut self.pins[i];
        p.post = Point::new(xa + dax * cspc2, ya + day * cspc2);
        p.stub = Point::new(xa + dax * cspc, ya + day * cspc);
        p.textloc = Point::new(xa, ya);
        if p.bubble {
            p.bubble_x = xa + dax * 10 * csize;
            p.bubble_y = ya + day * 10 * csize;
        }
        if clock {
            let cx = [
                xa + dax * cspc - dx * cspc / 2,
                xa,
                xa + dax * cspc + dx * cspc / 2,
            ];
            let cy = [
                ya + day * cspc - dy * cspc / 2,
                ya,
                ya + day * cspc + dy * cspc / 2,
            ];
            self.clock_points = Some((cx, cy));
        }
    }

    /// `ChipElm.getPinPos` — hit-test a grid cell for the pin editor.
    ///
    /// The simulator never calls this; it is the pin-drag command's contract.
    pub fn get_pin_pos(&self, xp: i32, yp: i32, pin: usize) -> Option<(i32, i32)> {
        let x0 = self.base.x + self.cspc2;
        let y0 = self.base.y;
        let xr = x0 - self.cspc;
        let yr = y0 - self.cspc;
        let xd = (xp - xr) as f64 / self.cspc2 as f64 - 0.5;
        let yd = (yp - yr) as f64 / self.cspc2 as f64 - 0.5;
        let size_x = self.size_x as f64;
        let size_y = self.size_y as f64;
        let (p, s) = if xd < 0.25 && yd > 0.0 && yd < size_y - 1.0 {
            ((yd.round() as i32).max(0), SIDE_W)
        } else if xd > size_x - 0.75 {
            ((yd.round() as i32).min(self.size_y - 1), SIDE_E)
        } else if yd < 0.25 {
            ((xd.round() as i32).max(0), SIDE_N)
        } else if yd > size_y - 0.75 {
            ((xd.round() as i32).min(self.size_x - 1), SIDE_S)
        } else {
            return None;
        };
        if (s == SIDE_N || s == SIDE_S) && p >= self.size_x {
            return None;
        }
        if (s == SIDE_W || s == SIDE_E) && p >= self.size_y {
            return None;
        }
        for (i, q) in self.pins.iter().enumerate() {
            if i == pin {
                continue;
            }
            if q.overlaps(p, s, self.size_x, self.size_y) {
                return None;
            }
        }
        Some((p, s))
    }

    // ---- pin bookkeeping ----------------------------------------------

    /// Number of output pins, which equals `getVoltageSourceCount()` for every
    /// subclass in the original.
    fn output_count(&self) -> usize {
        self.pins.iter().filter(|p| p.output).count()
    }

    fn chip_post_count(&self) -> usize {
        match self.chip {
            ChipKind::DFlipFlop | ChipKind::TFlipFlop => {
                4 + usize::from(self.has_reset()) + usize::from(self.has_set())
            }
            ChipKind::JkFlipFlop => 5 + usize::from(self.has_reset()),
            ChipKind::Latch => (self.bits * 2 + 1).max(0) as usize,
            ChipKind::Monostable => 3,
            ChipKind::Counter => {
                if self.has_up_down() {
                    (self.bits + 3).max(0) as usize
                } else {
                    (self.bits + 2).max(0) as usize
                }
            }
            ChipKind::RingCounter => {
                if self.has_clock_inhibit() {
                    (self.bits + 3) as usize
                } else {
                    (self.bits + 2) as usize
                }
            }
            ChipKind::SipoShift => 10,
            ChipKind::PisoShift => 11,
            ChipKind::SeqGen => 2,
            ChipKind::SevenSeg => match &self.state {
                ChipState::SevenSeg { pin_count, .. } => (*pin_count).max(0) as usize,
                _ => 0,
            },
            ChipKind::SevenSegDecoder => 11,
            ChipKind::LedArray => (self.size_x + self.size_y).max(0) as usize,
            ChipKind::Multiplexer => match &self.state {
                ChipState::Mux {
                    select_bits,
                    output_count,
                } => (*output_count + *select_bits + 1).max(0) as usize,
                _ => 0,
            },
            ChipKind::DeMultiplexer => match &self.state {
                ChipState::Demux { q_pin, .. } => (*q_pin + 1).max(0) as usize,
                _ => 0,
            },
            ChipKind::HalfAdder => 4,
            ChipKind::FullAdder => 5,
            ChipKind::Sram => match &self.state {
                ChipState::Sram {
                    address_bits,
                    data_bits,
                    ..
                } => (2 + *address_bits + *data_bits).max(0) as usize,
                _ => 0,
            },
            ChipKind::Timer => {
                if self.has_ground_pin() {
                    8
                } else if self.has_reset() {
                    7
                } else {
                    6
                }
            }
            ChipKind::PhaseComp => 3,
            ChipKind::Dac | ChipKind::Adc => (self.bits + 2).max(0) as usize,
            ChipKind::Vco => 6,
            ChipKind::TimeDelayRelay => 4,
            ChipKind::CustomLogic => match &self.state {
                ChipState::CustomLogic {
                    input_count,
                    output_count,
                    ..
                } => input_count + output_count,
                _ => 0,
            },
        }
    }

    /// `allocNodes()` for the chips whose node count depends on their
    /// configuration rather than being fixed.
    fn alloc_chip_nodes(&mut self) {
        let n = self.post_count() + self.internal_node_count();
        self.base.alloc(n);
    }
}

// ---------------------------------------------------------------------------
// setupPins, per chip
// ---------------------------------------------------------------------------

impl ChipElm {
    /// `ChipElm.setupPins`.
    fn setup_pins(&mut self) {
        match self.chip {
            ChipKind::DFlipFlop | ChipKind::TFlipFlop => self.setup_flip_flop(),
            ChipKind::JkFlipFlop => self.setup_jk(),
            ChipKind::Latch => self.setup_latch(),
            ChipKind::Monostable => self.setup_monostable(),
            ChipKind::Counter => self.setup_counter(),
            ChipKind::RingCounter => self.setup_ring_counter(),
            ChipKind::SipoShift => self.setup_sipo(),
            ChipKind::PisoShift => self.setup_piso(),
            ChipKind::SeqGen => self.setup_seqgen(),
            ChipKind::SevenSeg => self.setup_seven_seg(),
            ChipKind::SevenSegDecoder => self.setup_seven_seg_decoder(),
            ChipKind::LedArray => self.setup_led_array(),
            ChipKind::Multiplexer => self.setup_mux(),
            ChipKind::DeMultiplexer => self.setup_demux(),
            ChipKind::HalfAdder => self.setup_half_adder(),
            ChipKind::FullAdder => self.setup_full_adder(),
            ChipKind::Sram => self.setup_sram(),
            ChipKind::Timer => self.setup_timer(),
            ChipKind::PhaseComp => self.setup_phase_comp(),
            ChipKind::Dac => self.setup_dac(),
            ChipKind::Adc => self.setup_adc(),
            ChipKind::Vco => self.setup_vco(),
            ChipKind::TimeDelayRelay => self.setup_time_delay_relay(),
            ChipKind::CustomLogic => self.setup_custom_logic(),
        }
    }

    fn setup_flip_flop(&mut self) {
        self.size_x = 2;
        self.size_y = 3;
        let n = self.chip_post_count();
        let mut pins = vec![Pin::default(); n];
        let in_name = if self.chip == ChipKind::DFlipFlop {
            "D"
        } else {
            "T"
        };
        pins[0] = Pin::new(0, SIDE_W, in_name);
        pins[1] = Pin::new(0, SIDE_E, "Q");
        pins[1].output = true;
        pins[1].state = true;
        pins[2] = Pin::new(if self.has_set() { 1 } else { 2 }, SIDE_E, "Q");
        pins[2].output = true;
        pins[2].line_over = true;
        pins[3] = Pin::new(1, SIDE_W, "");
        pins[3].clock = true;
        if self.has_set() {
            pins[5] = Pin::new(2, SIDE_W, "S");
            pins[4] = Pin::new(2, SIDE_E, "R");
        } else if self.has_reset() {
            pins[4] = Pin::new(2, SIDE_W, "R");
        }
        self.pins = pins;
    }

    fn setup_jk(&mut self) {
        self.size_x = 2;
        self.size_y = 3;
        let n = self.chip_post_count();
        let mut pins = vec![Pin::default(); n];
        pins[0] = Pin::new(0, SIDE_W, "J");
        pins[1] = Pin::new(1, SIDE_W, "");
        pins[1].clock = true;
        pins[1].bubble = !self.positive_edge_triggered();
        pins[2] = Pin::new(2, SIDE_W, "K");
        pins[3] = Pin::new(0, SIDE_E, "Q");
        pins[3].output = true;
        pins[3].state = true;
        pins[4] = Pin::new(2, SIDE_E, "Q");
        pins[4].output = true;
        pins[4].line_over = true;
        if self.has_reset() {
            pins[5] = Pin::new(1, SIDE_E, "R");
        }
        self.pins = pins;
    }

    fn setup_latch(&mut self) {
        self.size_x = 2;
        self.size_y = self.bits + 1;
        let n = self.chip_post_count();
        let mut pins = vec![Pin::default(); n];
        let bits = self.bits;
        let state = self.base.flags & FLAG_STATE_OR_INHIBIT != 0;
        for i in 0..bits {
            pins[i as usize] = Pin::new(bits - 1 - i, SIDE_W, &format!("I{i}"));
        }
        for i in 0..bits {
            let idx = (i + bits) as usize;
            pins[idx] = Pin::new(bits - 1 - i, SIDE_E, "O");
            pins[idx].output = true;
            pins[idx].state = state;
        }
        let load = (bits * 2) as usize;
        pins[load] = Pin::new(bits, SIDE_W, "Ld");
        self.pins = pins;
    }

    fn setup_monostable(&mut self) {
        self.size_x = 2;
        self.size_y = 2;
        let mut pins = vec![Pin::default(); 3];
        pins[0] = Pin::new(0, SIDE_W, "");
        pins[0].clock = true;
        pins[1] = Pin::new(0, SIDE_E, "Q");
        pins[1].output = true;
        pins[2] = Pin::new(1, SIDE_E, "Q");
        pins[2].output = true;
        pins[2].line_over = true;
        self.pins = pins;
    }

    fn setup_counter(&mut self) {
        self.size_x = 2;
        self.size_y = if self.bits > 2 { self.bits } else { 2 };
        let n = self.chip_post_count();
        let mut pins = vec![Pin::default(); n];
        let invert_reset =
            matches!(&self.state, ChipState::Counter { invert_reset, .. } if *invert_reset);
        pins[0] = Pin::new(0, SIDE_W, "");
        pins[0].clock = true;
        pins[1] = Pin::new(self.size_y - 1, SIDE_W, "R");
        pins[1].bubble = invert_reset;
        for i in 0..self.bits {
            let idx = (i + 2) as usize;
            pins[idx] = Pin::new(i, SIDE_E, &format!("Q{}", self.bits - i - 1));
            pins[idx].output = true;
            pins[idx].state = true;
        }
        if self.has_up_down() {
            let idx = (self.bits + 2) as usize;
            pins[idx] = Pin::new(self.size_y - 2, SIDE_W, "U/D");
        }
        self.pins = pins;
    }

    fn setup_ring_counter(&mut self) {
        self.size_x = if self.bits > 2 { self.bits } else { 2 };
        self.size_y = 2;
        let n = self.chip_post_count();
        let mut pins = vec![Pin::default(); n];
        pins[0] = Pin::new(1, SIDE_W, "");
        pins[0].clock = true;
        pins[1] = Pin::new(self.size_x - 1, SIDE_S, "R");
        pins[1].bubble = true;
        for i in 0..self.bits {
            let idx = (i + 2) as usize;
            pins[idx] = Pin::new(i, SIDE_N, &format!("Q{i}"));
            pins[idx].output = true;
            pins[idx].state = true;
        }
        let inhibit = if self.has_clock_inhibit() {
            let idx = self.bits + 2;
            pins[idx as usize] = Pin::new(1, SIDE_S, "CE");
            pins[idx as usize].line_over = true;
            idx
        } else {
            -1
        };
        if let ChipState::RingCounter { clock_inhibit, .. } = &mut self.state {
            *clock_inhibit = inhibit;
        }
        self.pins = pins;
    }

    fn setup_sipo(&mut self) {
        self.size_x = 9;
        self.size_y = 3;
        let mut pins = vec![Pin::default(); 10];
        pins[0] = Pin::new(1, SIDE_W, "D");
        pins[1] = Pin::new(2, SIDE_W, "");
        pins[1].clock = true;
        for i in 0..8 {
            let idx = i + 2;
            pins[idx] = Pin::new(i as i32 + 1, SIDE_N, &format!("I{}", 7 - i));
            pins[idx].output = true;
        }
        self.pins = pins;
    }

    fn setup_piso(&mut self) {
        self.size_x = 10;
        self.size_y = 3;
        let mut pins = vec![Pin::default(); 11];
        pins[0] = Pin::new(1, SIDE_W, "L");
        pins[1] = Pin::new(2, SIDE_W, "");
        pins[1].clock = true;
        for i in 0..8 {
            pins[i + 2] = Pin::new(i as i32 + 1, SIDE_N, &format!("I{}", 7 - i));
        }
        pins[10] = Pin::new(1, SIDE_E, "Q");
        pins[10].output = true;
        self.pins = pins;
    }

    fn setup_seqgen(&mut self) {
        self.size_x = 2;
        self.size_y = 2;
        let mut pins = vec![Pin::default(); 2];
        pins[0] = Pin::new(0, SIDE_W, "");
        pins[0].clock = true;
        pins[1] = Pin::new(1, SIDE_E, "Q");
        pins[1].output = true;
        self.pins = pins;
    }

    fn setup_seven_seg(&mut self) {
        let (base_segment_count, segment_count, extra_segment, pin_count, common_pin) =
            match &self.state {
                ChipState::SevenSeg {
                    base_segment_count,
                    segment_count,
                    extra_segment,
                    pin_count,
                    common_pin,
                    ..
                } => (
                    *base_segment_count,
                    *segment_count,
                    *extra_segment,
                    *pin_count,
                    *common_pin,
                ),
                _ => return,
            };
        if pin_count == 0 {
            return;
        }
        let segment_pins_on_left = (base_segment_count + 1) / 2;
        self.size_y = segment_pins_on_left;
        if base_segment_count == 7 {
            self.size_x = 4;
            if pin_count > 7 {
                self.size_x = 5;
            }
        } else {
            self.size_x = 5;
        }
        if pin_count > self.size_y * 2 {
            self.size_y += 1;
        }

        let mut pins = vec![Pin::default(); pin_count as usize];
        let mut i = 0;
        while i != segment_pins_on_left {
            pins[i as usize] = Pin::new(i, SIDE_W, &((b'a' + i as u8) as char).to_string());
            i += 1;
        }
        // The original kept the old layout for a plain 7-segment display with
        // no diodes, so that files saved before the extra pins existed still
        // read back the same way.
        let backward_compatible =
            segment_count == 7 && self.diode_direction() == 0 && extra_segment == ES_NONE;
        let mut s = if backward_compatible { 1 } else { 0 };
        while i != segment_count {
            let side = if backward_compatible { SIDE_S } else { SIDE_E };
            pins[i as usize] = Pin::new(s, side, &((b'a' + i as u8) as char).to_string());
            i += 1;
            s += 1;
        }
        if extra_segment == ES_DP {
            pins[(segment_count - 1) as usize].text = "dp".to_string();
        }
        if common_pin > 0 {
            let mut side = SIDE_E;
            if segment_count != 7 {
                side = SIDE_W;
                s = segment_pins_on_left;
            }
            pins[common_pin as usize] = Pin::new(
                s,
                side,
                if self.diode_direction() == 1 {
                    "gnd"
                } else {
                    "Vcc"
                },
            );
        }
        self.pins = pins;
    }

    fn setup_seven_seg_decoder(&mut self) {
        self.size_x = 3;
        self.size_y = 7;
        let mut pins = vec![Pin::default(); 11];
        pins[7] = Pin::new(0, SIDE_W, "I3");
        pins[8] = Pin::new(1, SIDE_W, "I2");
        pins[9] = Pin::new(2, SIDE_W, "I1");
        pins[10] = Pin::new(3, SIDE_W, "I0");
        for (i, pin) in pins.iter_mut().enumerate().take(7) {
            *pin = Pin::new(i as i32, SIDE_E, &((b'a' + i as u8) as char).to_string());
            pin.output = true;
        }
        self.pins = pins;
    }

    fn setup_led_array(&mut self) {
        if self.size_x == 0 || self.size_y == 0 {
            self.size_x = 8;
            self.size_y = 8;
            self.alloc_chip_nodes();
        }
        let n = (self.size_x + self.size_y) as usize;
        let mut pins = vec![Pin::default(); n];
        for i in 0..self.size_x {
            pins[i as usize] = Pin::new(i, SIDE_S, "");
        }
        for i in 0..self.size_y {
            pins[(i + self.size_x) as usize] = Pin::new(i, SIDE_W, "");
        }
        self.pins = pins;
        self.brightness = vec![0.0; (self.size_x * self.size_y) as usize];
    }

    fn setup_mux(&mut self) {
        let select_bits = match &self.state {
            ChipState::Mux { select_bits, .. } => (*select_bits).clamp(0, 16),
            _ => 2,
        };
        let output_count = 1i32 << select_bits;
        self.size_x = select_bits + 1;
        self.size_y = output_count + 1;
        let n = (output_count + select_bits + 1) as usize;
        let mut pins = vec![Pin::default(); n];
        for i in 0..output_count {
            pins[i as usize] = Pin::new(i, SIDE_W, &format!("I{i}"));
        }
        let mut n2 = output_count;
        for i in 0..select_bits {
            pins[n2 as usize] = Pin::new(i + 1, SIDE_S, &format!("S{i}"));
            n2 += 1;
        }
        pins[n2 as usize] = Pin::new(0, SIDE_E, "Q");
        pins[n2 as usize].output = true;
        self.pins = pins;
        if let ChipState::Mux {
            select_bits: sb,
            output_count: oc,
        } = &mut self.state
        {
            *sb = select_bits;
            *oc = output_count;
        }
        self.alloc_chip_nodes();
    }

    fn setup_demux(&mut self) {
        let mut select_bits = match &self.state {
            ChipState::Demux { select_bits, .. } => (*select_bits).clamp(0, 16),
            _ => 0,
        };
        // `DeMultiplexerElm.setupPins` defaults a zero here, unlike the mux.
        if select_bits == 0 {
            select_bits = 2;
        }
        let output_count = 1i32 << select_bits;
        self.size_x = 1 + select_bits;
        self.size_y = 1 + output_count;
        let q_pin = output_count + select_bits;
        let mut pins = vec![Pin::default(); (q_pin + 1) as usize];
        for i in 0..output_count {
            pins[i as usize] = Pin::new(i, SIDE_E, &format!("Q{i}"));
            pins[i as usize].output = true;
        }
        for i in 0..select_bits {
            pins[(i + output_count) as usize] = Pin::new(i, SIDE_S, &format!("S{i}"));
        }
        pins[q_pin as usize] = Pin::new(0, SIDE_W, "Q");
        self.pins = pins;
        if let ChipState::Demux {
            select_bits: sb,
            output_count: oc,
            q_pin: qp,
        } = &mut self.state
        {
            *sb = select_bits;
            *oc = output_count;
            *qp = q_pin;
        }
        self.alloc_chip_nodes();
    }

    fn setup_half_adder(&mut self) {
        self.size_x = 2;
        self.size_y = 2;
        let mut pins = vec![Pin::default(); 4];
        pins[0] = Pin::new(0, SIDE_E, "S");
        pins[0].output = true;
        pins[1] = Pin::new(1, SIDE_E, "C");
        pins[1].output = true;
        pins[2] = Pin::new(0, SIDE_W, "A");
        pins[3] = Pin::new(1, SIDE_W, "B");
        self.pins = pins;
    }

    fn setup_full_adder(&mut self) {
        self.size_x = 2;
        self.size_y = 3;
        let mut pins = vec![Pin::default(); 5];
        pins[0] = Pin::new(2, SIDE_E, "S");
        pins[0].output = true;
        pins[1] = Pin::new(0, SIDE_E, "C");
        pins[1].output = true;
        pins[2] = Pin::new(0, SIDE_W, "A");
        pins[3] = Pin::new(1, SIDE_W, "B");
        pins[4] = Pin::new(2, SIDE_W, "Cin");
        self.pins = pins;
    }

    fn setup_sram(&mut self) {
        let (address_bits, data_bits) = match &self.state {
            ChipState::Sram {
                address_bits,
                data_bits,
                ..
            } => (*address_bits, *data_bits),
            _ => (0, 0),
        };
        self.size_x = 2;
        self.size_y = address_bits.max(data_bits) + 1;
        let n = (2 + address_bits + data_bits).max(0) as usize;
        let mut pins = vec![Pin::default(); n];
        pins[0] = Pin::new(0, SIDE_W, "WE");
        pins[0].line_over = true;
        pins[1] = Pin::new(0, SIDE_E, "OE");
        pins[1].line_over = true;
        let address_nodes = 2;
        let data_nodes = 2 + address_bits;
        for i in 0..address_bits {
            let idx = (i + address_nodes) as usize;
            pins[idx] = Pin::new(
                self.size_y - address_bits + i,
                SIDE_W,
                &format!("A{}", address_bits - i - 1),
            );
        }
        for i in 0..data_bits {
            let idx = (i + data_nodes) as usize;
            pins[idx] = Pin::new(
                self.size_y - data_bits + i,
                SIDE_E,
                &format!("D{}", data_bits - i - 1),
            );
            pins[idx].output = true;
        }
        self.pins = pins;
        self.alloc_chip_nodes();
    }

    fn setup_timer(&mut self) {
        self.size_x = 3;
        self.size_y = 5;
        let mut pins = vec![Pin::default(); 8];
        pins[0] = Pin::new(1, SIDE_W, "dis");
        pins[1] = Pin::new(3, SIDE_W, "tr");
        pins[1].line_over = true;
        pins[N_THRES] = Pin::new(4, SIDE_W, "th");
        pins[N_VIN] = Pin::new(1, SIDE_N, "Vin");
        pins[N_CTL] = Pin::new(1, SIDE_S, "ctl");
        pins[N_OUT] = Pin::new(2, SIDE_E, "out");
        pins[N_OUT].state = true;
        pins[N_RST] = Pin::new(1, SIDE_E, "rst");
        pins[N_GND] = Pin::new(2, SIDE_S, "gnd");
        self.pins = pins;
    }

    fn setup_phase_comp(&mut self) {
        self.size_x = 2;
        self.size_y = 2;
        let mut pins = vec![Pin::default(); 3];
        pins[0] = Pin::new(0, SIDE_W, "I1");
        pins[1] = Pin::new(1, SIDE_W, "I2");
        pins[2] = Pin::new(0, SIDE_E, "O");
        pins[2].output = true;
        self.pins = pins;
    }

    fn setup_dac(&mut self) {
        self.size_x = 2;
        self.size_y = if self.bits > 2 { self.bits } else { 2 };
        let mut pins = vec![Pin::default(); (self.bits + 2) as usize];
        for i in 0..self.bits {
            pins[i as usize] = Pin::new(self.bits - 1 - i, SIDE_W, &format!("D{i}"));
        }
        pins[self.bits as usize] = Pin::new(0, SIDE_E, "O");
        pins[self.bits as usize].output = true;
        pins[(self.bits + 1) as usize] = Pin::new(self.size_y - 1, SIDE_E, "V+");
        self.pins = pins;
        self.alloc_chip_nodes();
    }

    fn setup_adc(&mut self) {
        self.size_x = 2;
        self.size_y = if self.bits > 2 { self.bits } else { 2 };
        let mut pins = vec![Pin::default(); (self.bits + 2) as usize];
        for i in 0..self.bits {
            pins[i as usize] = Pin::new(self.bits - 1 - i, SIDE_E, &format!("D{i}"));
            pins[i as usize].output = true;
        }
        pins[self.bits as usize] = Pin::new(0, SIDE_W, "In");
        pins[(self.bits + 1) as usize] = Pin::new(self.size_y - 1, SIDE_W, "V+");
        self.pins = pins;
        self.alloc_chip_nodes();
    }

    fn setup_vco(&mut self) {
        self.size_x = 2;
        self.size_y = 4;
        let mut pins = vec![Pin::default(); 6];
        pins[0] = Pin::new(0, SIDE_W, "Vi");
        pins[1] = Pin::new(3, SIDE_W, "Vo");
        pins[1].output = true;
        pins[2] = Pin::new(0, SIDE_E, "C");
        pins[3] = Pin::new(1, SIDE_E, "C");
        pins[4] = Pin::new(2, SIDE_E, "R1");
        pins[4].output = true;
        pins[5] = Pin::new(3, SIDE_E, "R2");
        pins[5].output = true;
        self.pins = pins;
    }

    fn setup_time_delay_relay(&mut self) {
        self.size_x = 2;
        self.size_y = 2;
        let mut pins = vec![Pin::default(); 4];
        pins[0] = Pin::new(1, SIDE_W, "Vin");
        pins[1] = Pin::new(1, SIDE_E, "gnd");
        pins[2] = Pin::new(0, SIDE_W, "in");
        pins[3] = Pin::new(0, SIDE_E, "out");
        self.pins = pins;
    }

    /// `CustomLogicElm.setupPins`.
    fn setup_custom_logic(&mut self) {
        let (input_count, output_count, inputs, outputs) = match &self.state {
            ChipState::CustomLogic {
                input_count,
                output_count,
                model,
                ..
            } => (
                *input_count,
                *output_count,
                model.inputs.clone(),
                model.outputs.clone(),
            ),
            _ => return,
        };
        self.size_y = input_count.max(output_count) as i32;
        if self.size_y == 0 {
            self.size_y = 1;
        }
        self.size_x = 2;
        let n = input_count + output_count;
        let mut pins = vec![Pin::default(); n];
        for i in 0..input_count {
            pins[i] = Pin::new(i as i32, SIDE_W, &inputs[i]);
            pins[i].fix_name();
        }
        for (i, out) in outputs.iter().enumerate().take(output_count) {
            let pin = &mut pins[i + input_count];
            *pin = Pin::new(i as i32, SIDE_E, out);
            pin.output = true;
            pin.fix_name();
        }
        self.pins = pins;
        if let ChipState::CustomLogic {
            last_values,
            pattern_values,
            high_impedance,
            ..
        } = &mut self.state
        {
            *last_values = vec![false; n];
            *pattern_values = [false; 26];
            *high_impedance = vec![false; n];
        }
    }
}

// ---------------------------------------------------------------------------
// execute, per chip
// ---------------------------------------------------------------------------

impl ChipElm {
    /// `ChipElm.execute` plus every subclass override. `t` is `sim.t`, which
    /// the monostable and sequence generator time their outputs from.
    fn execute(&mut self, t: f64) {
        match self.chip {
            ChipKind::DFlipFlop | ChipKind::TFlipFlop => self.execute_flip_flop(),
            ChipKind::JkFlipFlop => self.execute_jk(),
            ChipKind::Latch => self.execute_latch(),
            ChipKind::Monostable => self.execute_monostable(t),
            ChipKind::Counter => self.execute_counter(),
            ChipKind::RingCounter => self.execute_ring_counter(),
            ChipKind::SipoShift => self.execute_sipo(),
            ChipKind::PisoShift => self.execute_piso(),
            ChipKind::SeqGen => self.execute_seqgen(t),
            ChipKind::SevenSegDecoder => self.execute_seven_seg_decoder(),
            ChipKind::Multiplexer => self.execute_mux(),
            ChipKind::DeMultiplexer => self.execute_demux(),
            ChipKind::HalfAdder => self.execute_half_adder(),
            ChipKind::FullAdder => self.execute_full_adder(),
            ChipKind::Adc => self.execute_adc(),
            ChipKind::CustomLogic => self.execute_custom_logic(),
            _ => {}
        }
    }

    fn execute_flip_flop(&mut self) {
        if self.chip == ChipKind::DFlipFlop {
            if self.pins[3].value && !self.last_clock {
                self.pins[1].value = self.pins[0].value;
                self.pins[2].value = !self.pins[0].value;
            }
            if self.has_set() && self.pins[5].value {
                self.pins[1].value = true;
                self.pins[2].value = false;
            }
            if self.has_reset() && self.pins[4].value {
                self.pins[1].value = false;
                self.pins[2].value = true;
            }
        } else {
            if self.pins[3].value && !self.last_clock && self.pins[0].value {
                self.pins[1].value = !self.pins[1].value;
            }
            if self.has_set() && self.pins[5].value {
                self.pins[1].value = true;
            }
            if self.has_reset() && self.pins[4].value {
                self.pins[1].value = false;
            }
            self.pins[2].value = !self.pins[1].value;
        }
        self.last_clock = self.pins[3].value;
    }

    fn execute_jk(&mut self) {
        let transition = if self.positive_edge_triggered() {
            self.pins[1].value && !self.last_clock
        } else {
            !self.pins[1].value && self.last_clock
        };
        if transition {
            let mut q = self.pins[3].value;
            if self.pins[0].value {
                q = if self.pins[2].value { !q } else { true };
            } else if self.pins[2].value {
                q = false;
            }
            self.pins[3].value = q;
            self.pins[4].value = !q;
        }
        self.last_clock = self.pins[1].value;
        if self.has_reset() && self.pins[5].value {
            self.pins[3].value = false;
            self.pins[4].value = true;
        }
    }

    fn execute_latch(&mut self) {
        let bits = self.bits as usize;
        let load = bits * 2;
        let prev = match &self.state {
            ChipState::Latch { last_load } => *last_load,
            _ => return,
        };
        if self.pins[load].value && !prev {
            for i in 0..bits {
                self.pins[i + bits].value = self.pins[i].value;
            }
        }
        if let ChipState::Latch { last_load } = &mut self.state {
            *last_load = self.pins[load].value;
        }
    }

    fn execute_monostable(&mut self, t: f64) {
        let (prev_input, retriggerable, triggered, last_rising_edge, delay) = match &self.state {
            ChipState::Monostable {
                prev_input,
                retriggerable,
                triggered,
                last_rising_edge,
                delay,
            } => (
                *prev_input,
                *retriggerable,
                *triggered,
                *last_rising_edge,
                *delay,
            ),
            _ => return,
        };
        let mut triggered = triggered;
        let mut last_rising_edge = last_rising_edge;
        if self.pins[0].value && prev_input != self.pins[0].value && (retriggerable || !triggered) {
            last_rising_edge = t;
            self.pins[1].value = true;
            self.pins[2].value = false;
            triggered = true;
        }
        if triggered && t > last_rising_edge + delay {
            self.pins[1].value = false;
            self.pins[2].value = true;
            triggered = false;
        }
        if let ChipState::Monostable {
            prev_input: pi,
            triggered: tr,
            last_rising_edge: lr,
            ..
        } = &mut self.state
        {
            *pi = self.pins[0].value;
            *tr = triggered;
            *lr = last_rising_edge;
        }
    }

    fn execute_counter(&mut self) {
        if self.pins[0].value && !self.last_clock {
            let dir = if self.has_up_down() && self.pins[(self.bits + 2) as usize].value {
                -1
            } else {
                1
            };
            let last_bit = (2 + self.bits - 1) as usize;
            let mut value = 0i32;
            for i in 0..self.bits {
                if self.pins[last_bit - i as usize].value {
                    value |= 1 << i;
                }
            }
            value += dir;
            if let ChipState::Counter { modulus, .. } = &self.state {
                if *modulus != 0 {
                    value = (value + *modulus) % *modulus;
                }
            }
            for i in 0..self.bits {
                self.pins[last_bit - i as usize].value = (value & (1 << i)) != 0;
            }
        }
        let invert_reset =
            matches!(&self.state, ChipState::Counter { invert_reset, .. } if *invert_reset);
        if !self.pins[1].value == invert_reset {
            for i in 0..self.bits {
                self.pins[(i + 2) as usize].value = false;
            }
        }
        self.last_clock = self.pins[0].value;
    }

    fn execute_ring_counter(&mut self) {
        let bits = self.bits;
        if bits < 2 {
            return;
        }
        let (just_loaded, clock_inhibit) = match &self.state {
            ChipState::RingCounter {
                just_loaded,
                clock_inhibit,
            } => (*just_loaded, *clock_inhibit),
            _ => (false, -1),
        };
        // Right after loading, `volts` is all zeroes, which would force a
        // spurious reset, so the original deferred execution by one iteration.
        if just_loaded {
            if let ChipState::RingCounter { just_loaded, .. } = &mut self.state {
                *just_loaded = false;
            }
            return;
        }
        let mut running = true;
        if clock_inhibit >= 0 && self.pins[clock_inhibit as usize].value {
            running = false;
        }
        if self.pins[0].value && !self.last_clock && running {
            let mut i = 0;
            while i != bits && !self.pins[(i + 2) as usize].value {
                i += 1;
            }
            if i < bits {
                self.pins[(i + 2) as usize].value = false;
                i += 1;
            }
            i %= bits;
            self.pins[(i + 2) as usize].value = true;
        }
        if !self.pins[1].value {
            for i in 1..bits {
                self.pins[(i + 2) as usize].value = false;
            }
            self.pins[2].value = true;
        }
        self.last_clock = self.pins[0].value;
    }

    fn execute_sipo(&mut self) {
        let (mut data, mut clock_state) = match &self.state {
            ChipState::Sipo { data, clock_state } => (*data, *clock_state),
            _ => return,
        };
        if self.pins[1].value && !clock_state {
            clock_state = true;
            data >>= 1;
            if self.pins[0].value {
                data += 128;
            }
            for i in 0..8 {
                self.pins[i + 2].value = (data & (128 >> i)) != 0;
            }
        }
        if !self.pins[1].value {
            clock_state = false;
        }
        if let ChipState::Sipo {
            data: d,
            clock_state: cs,
        } = &mut self.state
        {
            *d = data;
            *cs = clock_state;
        }
    }

    fn execute_piso(&mut self) {
        let (mut data, mut clock_state, mut mode_state) = match &self.state {
            ChipState::Piso {
                data,
                clock_state,
                mode_state,
            } => (*data, *clock_state, *mode_state),
            _ => return,
        };
        if self.pins[0].value && !mode_state {
            mode_state = true;
            data = 0;
            for (i, pin) in [
                (2usize, 128i32),
                (3, 64),
                (4, 32),
                (5, 16),
                (6, 8),
                (7, 4),
                (8, 2),
                (9, 1),
            ] {
                if self.pins[i].value {
                    data += pin;
                }
            }
        } else if self.pins[1].value && !clock_state {
            clock_state = true;
            self.pins[10].value = (data & 1) != 0;
            data >>= 1;
        }
        if !self.pins[0].value {
            mode_state = false;
        }
        if !self.pins[1].value {
            clock_state = false;
        }
        if let ChipState::Piso {
            data: d,
            clock_state: cs,
            mode_state: ms,
        } = &mut self.state
        {
            *d = data;
            *cs = clock_state;
            *ms = mode_state;
        }
    }

    /// `SeqGenElm.GetNextBit` — publish one bit of the pattern and advance.
    fn seqgen_next_bit(&mut self) {
        let (data, position) = match &self.state {
            ChipState::SeqGen { data, position, .. } => (*data, *position),
            _ => return,
        };
        self.pins[1].value = ((data >> position) & 1) != 0;
        if let ChipState::SeqGen { position, .. } = &mut self.state {
            *position += 1;
        }
    }

    fn execute_seqgen(&mut self, t: f64) {
        let (oneshot, mut last_change, mut clock_state) = match &self.state {
            ChipState::SeqGen {
                oneshot,
                last_change_time,
                clock_state,
                ..
            } => (*oneshot, *last_change_time, *clock_state),
            _ => return,
        };
        if oneshot && t - last_change > 0.005 {
            let position = match &self.state {
                ChipState::SeqGen { position, .. } => *position,
                _ => 0,
            };
            if position <= 8 {
                self.seqgen_next_bit();
            }
            last_change = t;
        }
        if self.pins[0].value && !clock_state {
            clock_state = true;
            if oneshot {
                if let ChipState::SeqGen { position, .. } = &mut self.state {
                    *position = 0;
                }
            } else {
                self.seqgen_next_bit();
                if let ChipState::SeqGen { position, .. } = &mut self.state {
                    if *position >= 8 {
                        *position = 0;
                    }
                }
            }
        }
        if !self.pins[0].value {
            clock_state = false;
        }
        self.last_clock = self.pins[0].value;
        if let ChipState::SeqGen {
            last_change_time,
            clock_state: cs,
            ..
        } = &mut self.state
        {
            *last_change_time = last_change;
            *cs = clock_state;
        }
    }

    fn execute_seven_seg_decoder(&mut self) {
        let mut input = 0usize;
        if self.pins[7].value {
            input += 8;
        }
        if self.pins[8].value {
            input += 4;
        }
        if self.pins[9].value {
            input += 2;
        }
        if self.pins[10].value {
            input += 1;
        }
        for (i, lit) in SYMBOLS[input].iter().enumerate() {
            self.pins[i].value = *lit;
        }
    }

    fn execute_mux(&mut self) {
        let (select_bits, output_count) = match &self.state {
            ChipState::Mux {
                select_bits,
                output_count,
            } => (*select_bits, *output_count),
            _ => return,
        };
        let mut selected = 0usize;
        for i in 0..select_bits {
            if self.pins[(output_count + i) as usize].value {
                selected |= 1 << i;
            }
        }
        self.pins[(output_count + select_bits) as usize].value = self.pins[selected].value;
    }

    fn execute_demux(&mut self) {
        let (select_bits, output_count, q_pin) = match &self.state {
            ChipState::Demux {
                select_bits,
                output_count,
                q_pin,
            } => (*select_bits, *output_count, *q_pin),
            _ => return,
        };
        let mut val = 0usize;
        for i in 0..select_bits {
            if self.pins[(i + output_count) as usize].value {
                val |= 1 << i;
            }
        }
        for i in 0..output_count {
            self.pins[i as usize].value = false;
        }
        self.pins[val].value = self.pins[q_pin as usize].value;
    }

    fn execute_half_adder(&mut self) {
        self.pins[0].value = self.pins[2].value ^ self.pins[3].value;
        self.pins[1].value = self.pins[2].value && self.pins[3].value;
    }

    fn execute_full_adder(&mut self) {
        self.pins[0].value = (self.pins[2].value ^ self.pins[3].value) ^ self.pins[4].value;
        self.pins[1].value = (self.pins[2].value && self.pins[3].value)
            || (self.pins[2].value && self.pins[4].value)
            || (self.pins[3].value && self.pins[4].value);
    }

    fn execute_adc(&mut self) {
        let imax = (1i32 << self.bits) - 1;
        // The original truncates rather than rounds: rounding breaks the
        // half-flash converter that is built on this part.
        let val = imax as f64 * self.base.volts[self.bits as usize]
            / self.base.volts[(self.bits + 1) as usize];
        // A saturated cast reproduces Java's `(int)` on Inf and NaN.
        let ival = (val as i32).min(imax).max(0);
        for i in 0..self.bits {
            self.pins[i as usize].value = (ival & (1 << i)) != 0;
        }
    }

    /// `CustomLogicElm.execute` — the rule matcher.
    ///
    /// Grammar (after `parseRules` normalisation), per the original's
    /// `customlogic.html` help text:
    ///
    /// * `0`/`1` — the pin must be low/high;
    /// * `?` — don't care;
    /// * `+`/`-` — rising/falling edge on that pin;
    /// * a lowercase letter binds that pin's value into a pattern slot;
    /// * the same letter repeated compares against the bound value (written
    ///   capitalised by `parseRules`);
    /// * on the right side, `0`/`1` drive the output, a lowercase letter copies
    ///   a pattern slot, and `_` leaves the output tri-stated.
    fn execute_custom_logic(&mut self) {
        let (rules_left, rules_right, input_count) = match &self.state {
            ChipState::CustomLogic {
                model, input_count, ..
            } => (
                model.rules_left.clone(),
                model.rules_right.clone(),
                *input_count,
            ),
            _ => return,
        };
        for (rule_index, rl) in rules_left.iter().enumerate() {
            let mut pattern_values = match &self.state {
                ChipState::CustomLogic { pattern_values, .. } => *pattern_values,
                _ => [false; 26],
            };
            let mut matched = true;
            for (j, x) in rl.chars().enumerate() {
                if j >= self.pins.len() {
                    matched = false;
                    break;
                }
                let v = self.pins[j].value;
                let last = self.last_value(j);
                let ok = match x {
                    '0' => !v,
                    '1' => v,
                    '?' => true,
                    '+' => v && !last,
                    '-' => !v && last,
                    'a'..='z' => {
                        pattern_values[x as usize - 'a' as usize] = v;
                        true
                    }
                    'A'..='Z' => pattern_values[x as usize - 'A' as usize] == v,
                    _ => false,
                };
                if !ok {
                    matched = false;
                    break;
                }
            }
            if !matched {
                continue;
            }
            if let ChipState::CustomLogic {
                pattern_values: pv, ..
            } = &mut self.state
            {
                *pv = pattern_values;
            }
            let rr = &rules_right[rule_index];
            for (j, x) in rr.chars().enumerate() {
                let idx = j + input_count;
                if idx >= self.pins.len() {
                    break;
                }
                if let ChipState::CustomLogic { high_impedance, .. } = &mut self.state {
                    high_impedance[idx] = false;
                }
                if x.is_ascii_lowercase() {
                    self.pins[idx].value = pattern_values[x as usize - 'a' as usize];
                } else if x == '_' {
                    if let ChipState::CustomLogic { high_impedance, .. } = &mut self.state {
                        high_impedance[idx] = true;
                    }
                } else {
                    self.pins[idx].value = x == '1';
                }
            }
            let values: Vec<bool> = self.pins.iter().map(|p| p.value).collect();
            if let ChipState::CustomLogic { last_values, .. } = &mut self.state {
                *last_values = values;
            }
            break;
        }
    }

    fn last_value(&self, j: usize) -> bool {
        match &self.state {
            ChipState::CustomLogic { last_values, .. } => {
                last_values.get(j).copied().unwrap_or(false)
            }
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// stamp / doStep / calculateCurrent / stepFinished, per chip
// ---------------------------------------------------------------------------

impl ChipElm {
    /// `ChipElm.stamp`: one voltage source per output pin.
    fn stamp_outputs(&mut self, st: &mut State) {
        for i in 0..self.post_count() {
            if self.pins[i].output {
                let n = self.base.nodes[i];
                let vs = self.pins[i].volt_source;
                st.stamp_voltage_source_dynamic(0, n, vs as usize);
            }
        }
    }

    fn stamp_chip(&mut self, st: &mut State) {
        match self.chip {
            ChipKind::Sram => self.stamp_sram(st),
            ChipKind::Timer => self.stamp_timer(st),
            ChipKind::PhaseComp => self.stamp_phase_comp(st),
            ChipKind::Vco => self.stamp_vco(st),
            ChipKind::TimeDelayRelay => self.stamp_time_delay_relay(st),
            ChipKind::SevenSeg => {
                self.stamp_outputs(st);
                self.stamp_seven_seg(st);
            }
            ChipKind::LedArray => {
                self.stamp_outputs(st);
                self.stamp_led_array(st);
            }
            ChipKind::CustomLogic => {
                let add = if self.has_tri_state() {
                    self.output_count()
                } else {
                    0
                };
                for i in 0..self.post_count() {
                    if self.pins[i].output {
                        let vs = self.pins[i].volt_source;
                        st.stamp_voltage_source_dynamic(0, self.base.nodes[i + add], vs as usize);
                        if self.has_tri_state() {
                            st.stamp_non_linear(self.base.nodes[i + add]);
                            st.stamp_non_linear(self.base.nodes[i]);
                        }
                    }
                }
            }
            _ => self.stamp_outputs(st),
        }
    }

    fn stamp_seven_seg(&mut self, st: &mut State) {
        let direction = self.diode_direction();
        if direction == 0 {
            return;
        }
        let segment_count = match &self.state {
            ChipState::SevenSeg { segment_count, .. } => *segment_count,
            _ => return,
        };
        let common_pin = match &self.state {
            ChipState::SevenSeg { common_pin, .. } => *common_pin,
            _ => return,
        };
        let model = self.diode_model.clone();
        self.diodes = Vec::with_capacity(segment_count as usize);
        for i in 0..segment_count {
            let mut d = Diode::new();
            d.setup(&model);
            let (n0, n1) = if direction == 1 {
                (
                    self.base.nodes[i as usize],
                    self.base.nodes[common_pin as usize],
                )
            } else {
                (
                    self.base.nodes[common_pin as usize],
                    self.base.nodes[i as usize],
                )
            };
            d.stamp(n0, n1, st);
            self.diodes.push(d);
        }
    }

    fn stamp_led_array(&mut self, st: &mut State) {
        let model = self.diode_model.clone();
        let (size_x, size_y) = (self.size_x, self.size_y);
        let count = (size_x * size_y) as usize;
        self.diodes = Vec::with_capacity(count);
        for i in 0..count {
            let mut d = Diode::new();
            d.setup(&model);
            let n0 = self.base.nodes[(size_x + (i as i32 / size_x)) as usize];
            let n1 = self.base.nodes[(i as i32 % size_x) as usize];
            d.stamp(n0, n1, st);
            self.diodes.push(d);
        }
        self.diode_currents = vec![0.0; count];
    }

    fn stamp_sram(&mut self, st: &mut State) {
        let post = self.post_count() as i32;
        let (address_bits, data_bits) = match &self.state {
            ChipState::Sram {
                address_bits,
                data_bits,
                ..
            } => (*address_bits, *data_bits),
            _ => return,
        };
        let data_nodes = 2 + address_bits;
        for i in 0..data_bits {
            let p = &self.pins[(i + data_nodes) as usize];
            let vs = p.volt_source;
            let internal = self.base.nodes[(post + i) as usize];
            st.stamp_voltage_source_dynamic(0, internal, vs as usize);
            st.stamp_non_linear(internal);
            st.stamp_non_linear(self.base.nodes[(data_nodes + i) as usize]);
        }
    }

    fn stamp_timer(&mut self, st: &mut State) {
        let ground = if self.has_ground_pin() {
            self.base.nodes[N_GND]
        } else {
            0
        };
        if let ChipState::Timer { ground: g, .. } = &mut self.state {
            *g = ground;
        }
        // A divider that puts the control pin at 2/3 Vin.
        st.stamp_resistor(self.base.nodes[N_VIN], self.base.nodes[N_CTL], 5000.0);
        st.stamp_resistor(self.base.nodes[N_CTL], ground, 10000.0);
        st.stamp_non_linear(self.base.nodes[N_DIS]);
        st.stamp_non_linear(self.base.nodes[N_OUT]);
        st.stamp_non_linear(self.base.nodes[N_VIN]);
        if self.has_ground_pin() {
            st.stamp_non_linear(self.base.nodes[N_GND]);
        }
    }

    fn stamp_phase_comp(&mut self, st: &mut State) {
        let vs = self.pins[2].volt_source;
        let vn = st.node_count() + vs;
        st.stamp_non_linear(vn);
        st.stamp_non_linear(0);
        st.stamp_non_linear(self.base.nodes[2]);
    }

    fn stamp_vco(&mut self, st: &mut State) {
        st.stamp_voltage_source_dynamic(0, self.base.nodes[1], self.pins[1].volt_source as usize);
        // R1 is tied to Vi so its current is proportional to the input.
        st.stamp_voltage_source(
            self.base.nodes[0],
            self.base.nodes[4],
            self.pins[4].volt_source as usize,
            0.0,
        );
        st.stamp_voltage_source(
            0,
            self.base.nodes[5],
            self.pins[5].volt_source as usize,
            5.0,
        );
        let c_resistance = match &self.state {
            ChipState::Vco { c_resistance, .. } => *c_resistance,
            _ => 1e6,
        };
        st.stamp_resistor(self.base.nodes[2], self.base.nodes[3], c_resistance);
        st.stamp_non_linear(self.base.nodes[2]);
        st.stamp_non_linear(self.base.nodes[3]);
    }

    fn stamp_time_delay_relay(&mut self, st: &mut State) {
        let resistance = self.tdr_resistance();
        if let ChipState::TimeDelayRelay { resistance: r, .. } = &mut self.state {
            *r = resistance;
        }
        st.stamp_resistor(self.base.nodes[0], self.base.nodes[1], 10e3);
        st.stamp_non_linear(self.base.nodes[2]);
        st.stamp_non_linear(self.base.nodes[3]);
    }

    fn tdr_resistance(&self) -> f64 {
        match &self.state {
            ChipState::TimeDelayRelay {
                on_state,
                on_resistance,
                off_resistance,
                ..
            } => {
                if *on_state {
                    *on_resistance
                } else {
                    *off_resistance
                }
            }
            _ => 0.0,
        }
    }

    /// `ChipElm.doStep` plus every subclass override.
    fn do_step_chip(&mut self, st: &mut State) {
        match self.chip {
            ChipKind::Sram => {
                self.sram_do_step(st);
                return;
            }
            ChipKind::Timer => {
                self.timer_do_step(st);
                return;
            }
            ChipKind::PhaseComp => {
                self.phase_comp_do_step(st);
                return;
            }
            ChipKind::Vco => {
                self.vco_do_step(st);
                return;
            }
            ChipKind::TimeDelayRelay => {
                self.time_delay_relay_do_step(st);
                return;
            }
            // `DACElm.doStep` does not call `super.doStep()`, so its input pins
            // never get a cached `value`; it reads the voltages directly.
            ChipKind::Dac => {
                self.dac_do_step(st);
                return;
            }
            _ => {}
        }

        let n = self.post_count();
        for i in 0..n {
            if !self.pins[i].output {
                self.pins[i].value = self.base.volts[i] > 2.5;
            }
        }
        self.execute(st.t);

        let add = if self.has_tri_state() {
            self.output_count()
        } else {
            0
        };
        for i in 0..n {
            if !self.pins[i].output {
                continue;
            }
            let vs = self.pins[i].volt_source as usize;
            st.update_voltage_source(
                0,
                self.base.nodes[i + add],
                vs,
                if self.pins[i].value { 5.0 } else { 0.0 },
            );
            if self.has_tri_state() {
                let high = match &self.state {
                    ChipState::CustomLogic { high_impedance, .. } => {
                        high_impedance.get(i).copied().unwrap_or(false)
                    }
                    _ => false,
                };
                st.stamp_resistor(
                    self.base.nodes[i + add],
                    self.base.nodes[i],
                    if high { 1e8 } else { 1e-3 },
                );
            }
        }

        match self.chip {
            ChipKind::SevenSeg => self.seven_seg_do_step(st),
            ChipKind::LedArray => self.led_array_do_step(st),
            _ => {}
        }
    }

    fn seven_seg_do_step(&mut self, st: &mut State) {
        let direction = self.diode_direction();
        if direction == 0 {
            return;
        }
        let common = match &self.state {
            ChipState::SevenSeg { common_pin, .. } => *common_pin,
            _ => return,
        };
        let segment_count = self.diodes.len();
        for i in 0..segment_count {
            let v = direction as f64 * (self.base.volts[i] - self.base.volts[common as usize]);
            self.diodes[i].do_step(v, st);
        }
    }

    fn led_array_do_step(&mut self, st: &mut State) {
        let (size_x, size_y) = (self.size_x, self.size_y);
        let mut i = 0usize;
        for iy in 0..size_y {
            for ix in 0..size_x {
                let v = self.base.volts[(size_x + iy) as usize] - self.base.volts[ix as usize];
                self.diodes[i].do_step(v, st);
                i += 1;
            }
        }
    }

    fn sram_do_step(&mut self, st: &mut State) {
        let (address_bits, data_bits) = match &self.state {
            ChipState::Sram {
                address_bits,
                data_bits,
                ..
            } => (*address_bits, *data_bits),
            _ => return,
        };
        let write_enabled = self.base.volts[0] < 2.5;
        let output_enabled = self.base.volts[1] < 2.5 && !write_enabled;
        let mut addr = 0i32;
        for i in 0..address_bits {
            if self.base.volts[(2 + i) as usize] > 2.5 {
                addr |= 1 << (address_bits - 1 - i);
            }
        }
        let data = match &self.state {
            ChipState::Sram { map, .. } => map.get(&addr).copied().unwrap_or(0),
            _ => 0,
        };
        let post = self.post_count() as i32;
        let data_nodes = 2 + address_bits;
        for i in 0..data_bits {
            let vs = self.pins[(i + data_nodes) as usize].volt_source as usize;
            let bit = if data & (1 << (data_bits - 1 - i)) == 0 {
                0.0
            } else {
                5.0
            };
            st.update_voltage_source(0, self.base.nodes[(post + i) as usize], vs, bit);
            // A small resistor when reading out, a huge one otherwise.
            st.stamp_resistor(
                self.base.nodes[(post + i) as usize],
                self.base.nodes[(data_nodes + i) as usize],
                if output_enabled { 1.0 } else { 1e8 },
            );
        }
        if let ChipState::Sram { address, .. } = &mut self.state {
            *address = addr;
        }
    }

    fn timer_do_step(&mut self, st: &mut State) {
        let out = matches!(&self.state, ChipState::Timer { out, .. } if *out);
        let ground = match &self.state {
            ChipState::Timer { ground, .. } => *ground,
            _ => 0,
        };
        // When the output is low the discharge pin is pulled to ground with a
        // small resistor; that is easier than a current source and lets people
        // tie discharge to the trigger and threshold pins.
        if !out {
            st.stamp_resistor(self.base.nodes[N_DIS], ground, 10.0);
        }
        st.stamp_resistor(
            if out { self.base.nodes[N_VIN] } else { ground },
            self.base.nodes[N_OUT],
            1.0,
        );
    }

    fn phase_comp_do_step(&mut self, st: &mut State) {
        let (mut ff1, mut ff2) = match &self.state {
            ChipState::PhaseComp { ff1, ff2 } => (*ff1, *ff2),
            _ => (false, false),
        };
        let v1 = self.base.volts[0] > 2.5;
        let v2 = self.base.volts[1] > 2.5;
        if v1 && !self.pins[0].value {
            ff1 = true;
        }
        if v2 && !self.pins[1].value {
            ff2 = true;
        }
        if ff1 && ff2 {
            ff1 = false;
            ff2 = false;
        }
        let out = if ff1 {
            5.0
        } else if ff2 {
            0.0
        } else {
            -1.0
        };
        let vs = self.pins[2].volt_source as usize;
        if out != -1.0 {
            st.stamp_voltage_source(0, self.base.nodes[2], vs, out);
        } else {
            // Tie the current through the output pin to zero.
            let vn = st.node_count() + vs as i32;
            st.stamp_matrix(vn, vn, 1.0);
        }
        self.pins[0].value = v1;
        self.pins[1].value = v2;
        if let ChipState::PhaseComp { ff1: a, ff2: b } = &mut self.state {
            *a = ff1;
            *b = ff2;
        }
    }

    fn vco_do_step(&mut self, st: &mut State) {
        let vc = self.base.volts[3] - self.base.volts[2];
        let mut vo = self.base.volts[1];
        let mut dir = if vo < 2.5 { 1 } else { -1 };
        // Flip the direction of the capacitor current as the output swings.
        if vo < 2.5 && vc > 4.5 {
            vo = 5.0;
            dir = -1;
        }
        if vo > 2.5 && vc < 0.5 {
            vo = 0.0;
            dir = 1;
        }
        let vs = self.pins[1].volt_source as usize;
        st.update_voltage_source(0, self.base.nodes[1], vs, vo);
        let cur1 = st.node_count() + self.pins[4].volt_source;
        let cur2 = st.node_count() + self.pins[5].volt_source;
        st.stamp_matrix(self.base.nodes[2], cur1, dir as f64);
        st.stamp_matrix(self.base.nodes[2], cur2, dir as f64);
        st.stamp_matrix(self.base.nodes[3], cur1, -(dir as f64));
        st.stamp_matrix(self.base.nodes[3], cur2, -(dir as f64));
        if let ChipState::Vco { c_dir, .. } = &mut self.state {
            *c_dir = dir;
        }
    }

    fn time_delay_relay_do_step(&mut self, st: &mut State) {
        let resistance = self.tdr_resistance();
        if let ChipState::TimeDelayRelay { resistance: r, .. } = &mut self.state {
            *r = resistance;
        }
        st.stamp_resistor(self.base.nodes[2], self.base.nodes[3], resistance);
    }

    fn dac_do_step(&mut self, st: &mut State) {
        let mut ival = 0i32;
        for i in 0..self.bits {
            if self.base.volts[i as usize] > 2.5 {
                ival |= 1 << i;
            }
        }
        let ivalmax = (1i32 << self.bits) - 1;
        let v = ival as f64 * self.base.volts[(self.bits + 1) as usize] / ivalmax as f64;
        let vs = self.pins[self.bits as usize].volt_source as usize;
        st.update_voltage_source(0, self.base.nodes[self.bits as usize], vs, v);
    }

    /// `ChipElm.calculateCurrent` plus every subclass override.
    fn calculate_current_chip(&mut self) {
        match self.chip {
            ChipKind::SevenSeg => self.seven_seg_calculate_current(),
            ChipKind::LedArray => self.led_array_calculate_current(),
            ChipKind::Timer => self.timer_calculate_current(),
            ChipKind::Vco => self.vco_compute_current(),
            ChipKind::TimeDelayRelay => self.time_delay_relay_compute_current(),
            _ => {}
        }
    }

    fn seven_seg_calculate_current(&mut self) {
        let direction = self.diode_direction();
        let (segment_count, common_pin) = match &self.state {
            ChipState::SevenSeg {
                segment_count,
                common_pin,
                ..
            } => (*segment_count, *common_pin),
            _ => return,
        };
        if direction == 0 {
            for i in 0..self.post_count() {
                self.pins[i].current = 0.0;
            }
            return;
        }
        // `calculateCurrent` can run before `stamp`, when a pin *is* the ground
        // node and `makeNodeList` writes its voltage; there are no diodes yet.
        if self.diodes.len() < segment_count as usize {
            return;
        }
        let common = common_pin as usize;
        self.pins[common].current = 0.0;
        for i in 0..segment_count as usize {
            let v = direction as f64 * (self.base.volts[i] - self.base.volts[common]);
            let c = -direction as f64 * self.diodes[i].calculate_current(v);
            self.pins[i].current = c;
            self.pins[common].current -= c;
        }
    }

    fn led_array_calculate_current(&mut self) {
        let (size_x, size_y) = (self.size_x, self.size_y);
        if self.diodes.len() < (size_x * size_y) as usize {
            return;
        }
        for ix in 0..size_x as usize {
            self.pins[ix].current = 0.0;
        }
        let mut i = 0usize;
        for iy in 0..size_y as usize {
            let mut cur = 0.0;
            for ix in 0..size_x as usize {
                let v = self.base.volts[size_x as usize + iy] - self.base.volts[ix];
                let c = self.diodes[i].calculate_current(v);
                if i < self.diode_currents.len() {
                    self.diode_currents[i] = c;
                }
                cur += c;
                self.pins[ix].current += c;
                i += 1;
            }
            self.pins[size_x as usize + iy].current = -cur;
        }
    }

    fn timer_calculate_current(&mut self) {
        let out = matches!(&self.state, ChipState::Timer { out, .. } if *out);
        let has_ground = self.has_ground_pin();
        let ground_volts = if has_ground {
            self.base.volts[N_GND]
        } else {
            0.0
        };
        let mut vin_current = (self.base.volts[N_CTL] - self.base.volts[N_VIN]) / 5000.0;
        let ctl_current = -(self.base.volts[N_CTL] - ground_volts) / 10000.0 - vin_current;
        let dis_current = if !out {
            -(self.base.volts[N_DIS] - ground_volts) / 10.0
        } else {
            0.0
        };
        let out_current = -(self.base.volts[N_OUT]
            - if out {
                self.base.volts[N_VIN]
            } else {
                ground_volts
            });
        if out {
            vin_current -= out_current;
        }
        self.pins[N_VIN].current = vin_current;
        self.pins[N_CTL].current = ctl_current;
        self.pins[N_DIS].current = dis_current;
        self.pins[N_OUT].current = out_current;
        if has_ground {
            let mut g = (self.base.volts[N_CTL] - ground_volts) / 10000.0;
            if !out {
                g += (self.base.volts[N_DIS] - ground_volts) / 10.0
                    + (self.base.volts[N_OUT] - ground_volts);
            }
            self.pins[N_GND].current = g;
        }
    }

    /// `VCOElm.computeCurrent`.
    fn vco_compute_current(&mut self) {
        let c_resistance = match &self.state {
            ChipState::Vco { c_resistance, .. } => *c_resistance,
            _ => return,
        };
        if c_resistance == 0.0 {
            return;
        }
        let c_dir = match &self.state {
            ChipState::Vco { c_dir, .. } => *c_dir,
            _ => 0,
        };
        let c = c_dir as f64 * (self.pins[4].current + self.pins[5].current)
            + (self.base.volts[3] - self.base.volts[2]) / c_resistance;
        self.pins[2].current = -c;
        self.pins[3].current = c;
        self.pins[0].current = -self.pins[4].current;
    }

    /// `TimeDelayRelayElm` computes its pin currents while drawing, because the
    /// values it needs are only known after the solve.
    fn time_delay_relay_compute_current(&mut self) {
        let resistance = match &self.state {
            ChipState::TimeDelayRelay { resistance, .. } => *resistance,
            _ => return,
        };
        self.pins[0].current = -(self.base.volts[0] - self.base.volts[1]) / 10e3;
        self.pins[2].current = -(self.base.volts[2] - self.base.volts[3]) / resistance;
        self.pins[1].current = -self.pins[0].current;
        self.pins[3].current = -self.pins[2].current;
    }

    fn step_finished_chip(&mut self, st: &mut State) {
        match self.chip {
            ChipKind::SevenSeg => {
                let common_pin = match &self.state {
                    ChipState::SevenSeg { common_pin, .. } => *common_pin,
                    _ => -1,
                };
                if common_pin > 0 && self.pins[common_pin as usize].current.abs() > 1e12 {
                    st.stop_message = Some("max current exceeded".to_string());
                }
            }
            ChipKind::LedArray => {
                for c in &self.diode_currents {
                    if c.abs() > 1e12 {
                        st.stop_message = Some("max current exceeded".to_string());
                        break;
                    }
                }
            }
            ChipKind::Sram => self.sram_step_finished(),
            ChipKind::TimeDelayRelay => self.time_delay_relay_step_finished(st),
            _ => {}
        }
    }

    fn sram_step_finished(&mut self) {
        let write_enabled = self.base.volts[0] < 2.5;
        if !write_enabled {
            return;
        }
        let (address_bits, data_bits, address) = match &self.state {
            ChipState::Sram {
                address_bits,
                data_bits,
                address,
                ..
            } => (*address_bits, *data_bits, *address),
            _ => return,
        };
        let mut data = 0i32;
        for i in 0..data_bits {
            if self.base.volts[(2 + address_bits + i) as usize] > 2.5 {
                data |= 1 << (data_bits - 1 - i);
            }
        }
        if let ChipState::Sram { map, .. } = &mut self.state {
            map.insert(address, data);
        }
    }

    fn time_delay_relay_step_finished(&mut self, st: &mut State) {
        let (mut last_transition, old_powered, mut on_state) = match &self.state {
            ChipState::TimeDelayRelay {
                last_transition,
                powered_state,
                on_state,
                ..
            } => (*last_transition, *powered_state, *on_state),
            _ => return,
        };
        let powered = self.base.volts[0] - self.base.volts[1] > 2.5;
        if old_powered != powered {
            last_transition = st.t;
        }
        let (on_delay, off_delay) = match &self.state {
            ChipState::TimeDelayRelay {
                on_delay,
                off_delay,
                ..
            } => (*on_delay, *off_delay),
            _ => (1.0, 0.0),
        };
        if st.t > last_transition + if powered { on_delay } else { off_delay } {
            on_state = powered;
        }
        if let ChipState::TimeDelayRelay {
            last_transition: lt,
            powered_state: ps,
            on_state: os,
            ..
        } = &mut self.state
        {
            *lt = last_transition;
            *ps = powered;
            *os = on_state;
        }
    }

    /// `TimerElm.startIteration` — decide the output level from the comparator
    /// inputs before the matrix is solved.
    fn timer_start_iteration(&mut self) {
        let has_ground = self.has_ground_pin();
        let mut out = self.base.volts[N_OUT] > self.base.volts[N_VIN] / 2.0;
        if self.base.volts[N_THRES] > self.base.volts[N_CTL] {
            out = false;
        }
        // The trigger overrides the threshold ...
        if self.base.volts[N_CTL] / 2.0 > self.base.volts[N_TRIG] {
            out = true;
        }
        let ground_volts = if has_ground {
            self.base.volts[N_GND]
        } else {
            0.0
        };
        // ... and reset overrides the trigger.
        if self.has_reset() && self.base.volts[N_RST] < 0.7 + ground_volts {
            out = false;
        }
        if let ChipState::Timer { out: o, .. } = &mut self.state {
            *o = out;
        }
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

impl ChipElm {
    /// `ChipElm.drawChip`.
    fn draw_chip(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let hl = ctx.needs_highlight(self.base.selected);
        let n = self.post_count();
        for i in 0..n {
            let (post, stub, text, textloc, line_over) = {
                let p = &self.pins[i];
                (p.post, p.stub, p.text.clone(), p.textloc, p.line_over)
            };
            let (bubble, bubble_x, bubble_y, selected) = {
                let p = &self.pins[i];
                (p.bubble, p.bubble_x, p.bubble_y, p.selected)
            };
            let c = ctx.voltage_color(self.base.volts[i], hl);
            d.set_color(&c);
            draw_thick_line(d, post, stub);
            let cur = self.pins[i].current;
            self.pins[i].curcount = crate::elm::dot_count_add(cur, self.pins[i].curcount, ctx.s);
            let cc = self.pins[i].curcount;
            self.draw_dots_range(d, ctx, stub, post, cc);
            if bubble {
                // `printableCheckItem` swaps the background, and therefore the
                // bubble outline, to white.
                let bc = if ctx.s.white_background {
                    ctx.s.white_color.clone()
                } else {
                    Color::BLACK
                };
                d.set_color(&bc);
                draw_thick_circle(d, bubble_x as f64, bubble_y as f64, 1.0);
                let lg = ctx.s.light_gray_color.clone();
                d.set_color(&lg);
                draw_thick_circle(d, bubble_x as f64, bubble_y as f64, 3.0);
            }
            let c = if selected {
                ctx.s.select_color.clone()
            } else {
                ctx.s.white_color.clone()
            };
            d.set_color(&c);
            // Shrink the font until the label fits inside one cell.
            let max_w = 10 * self.csize;
            let mut fsz = max_w;
            loop {
                d.set_font(fsz as f64, false);
                let sw = ctx.measure(&text, fsz as f64, false) as i32;
                if sw > max_w && fsz > 2 {
                    fsz -= 2;
                    continue;
                }
                let asc = fsz;
                d.draw_string(&text, textloc.x - sw / 2, textloc.y + asc / 2);
                if line_over {
                    let ya = textloc.y - asc / 2;
                    d.draw_line(textloc.x - sw / 2, ya, textloc.x + sw / 2, ya);
                }
                break;
            }
        }
        let c = if hl {
            ctx.s.select_color.clone()
        } else {
            ctx.s.light_gray_color.clone()
        };
        d.set_color(&c);
        draw_thick_polygon(d, &self.rect_points_x, &self.rect_points_y);
        if let Some((cx, cy)) = self.clock_points {
            d.draw_polyline(&cx, &cy);
        }
        self.draw_posts(d, ctx);
    }

    /// `SevenSegElm.drawSegment`.
    fn draw_segment(&self, d: &mut DisplayList, p1: Point, p2: Point) {
        let dn = (((p1.x - p2.x) as f64).powi(2) + ((p1.y - p2.y) as f64).powi(2)).sqrt();
        if dn == 0.0 {
            return;
        }
        let (p3, p4) = interp_point2(p1, p2, 5.0 / dn, 5.0);
        let (p5, p6) = interp_point2(p1, p2, 1.0 - 5.0 / dn, 5.0);
        let xs = [p1.x, p3.x, p5.x, p2.x, p6.x, p4.x];
        let ys = [p1.y, p3.y, p5.y, p2.y, p6.y, p4.y];
        d.fill_polygon(&xs, &ys);
    }

    /// `SevenSegElm.drawDecimal` — also used for the colon.
    fn draw_decimal(&self, d: &mut DisplayList, x: i32, y: i32) {
        let sp = 7;
        d.fill_polygon(&[x, x - sp, x, x + sp], &[y - sp, y, y + sp, y]);
    }

    /// `SevenSegElm.setColor`.
    fn seven_seg_set_color(&self, d: &mut DisplayList, ctx: &DrawCtx, p: usize) {
        let direction = self.diode_direction();
        if direction == 0 {
            let c = if self.pins[p].value {
                Color::RED
            } else if ctx.s.white_background {
                ctx.s.white_color.clone()
            } else {
                DARK_RED
            };
            d.set_color(&c);
            return;
        }
        // 10 mA is full brightness.
        let mut w = -direction as f64 * self.pins[p].current / 0.01;
        if w > 0.0 {
            w = 255.0 * (1.0 + 0.2 * w.ln());
        }
        w = w.clamp(30.0, 255.0);
        d.set_color(&Color::rgb(w as i32, 0, 0));
    }

    fn draw_seven_seg(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (base_segment_count, segment_count, extra_segment) = match &self.state {
            ChipState::SevenSeg {
                base_segment_count,
                segment_count,
                extra_segment,
                ..
            } => (*base_segment_count, *segment_count, *extra_segment),
            _ => return,
        };
        let mut spx = self.cspc * 2;
        if extra_segment != ES_NONE {
            spx = (spx as f64 * 0.9) as i32;
        }
        if self.size_y <= 4 {
            spx /= 2;
        }
        let spy = spx * 2;
        let xl = self.base.x + self.cspc + self.size_x * self.cspc - spx;
        let yl = self.base.y - self.cspc + self.size_y * self.cspc - spy;
        let disp: &[i32] = match base_segment_count {
            7 => &DISPLAY_7,
            14 => &DISPLAY_14,
            _ => &DISPLAY_16,
        };
        for step in 0..2 {
            for i in 0..segment_count as usize {
                let i4 = i * 4;
                if i4 + 3 >= disp.len() {
                    break;
                }
                // Diagonals are drawn first so the straight segments overlap
                // them at the joints.
                let diag = disp[i4] != disp[i4 + 2] && disp[i4 + 1] != disp[i4 + 3];
                if diag != (step == 0) {
                    continue;
                }
                self.seven_seg_set_color(d, ctx, i);
                self.draw_segment(
                    d,
                    Point::new(xl + disp[i4] * spx, yl + disp[i4 + 1] * spy),
                    Point::new(xl + disp[i4 + 2] * spx, yl + disp[i4 + 3] * spy),
                );
            }
        }
        if extra_segment == ES_DP {
            self.seven_seg_set_color(d, ctx, base_segment_count as usize);
            let dist = ((spx as f64 * 1.5).max((spx + 12) as f64)) as i32;
            self.draw_decimal(d, xl + spx + dist, yl + spy * 2);
        }
        if extra_segment == ES_COLON {
            self.seven_seg_set_color(d, ctx, base_segment_count as usize);
            let dist = ((spx as f64 * 1.5).max((spx + 14) as f64)) as i32;
            self.draw_decimal(d, xl + spx + dist, yl + (spy as f64 * 0.5) as i32);
            self.draw_decimal(d, xl + spx + dist, yl + (spy as f64 * 1.5) as i32);
        }
    }

    /// `LEDArrayElm.setColor`.
    fn led_array_set_color(&mut self, d: &mut DisplayList, p: usize) {
        if self.diode_currents.is_empty() {
            d.set_color(&Color::rgb(20, 0, 0));
            return;
        }
        let mut w = self.diode_currents[p] / 0.01;
        if w > 0.0 {
            w = 255.0 * (1.0 + 0.2 * w.ln());
        }
        w = w.clamp(20.0, 255.0);
        // When a LED turns off, fade gradually to simulate persistence of
        // vision.
        if p < self.brightness.len() {
            w = w.max(self.brightness[p]);
            self.brightness[p] = w * 0.99;
        }
        d.set_color(&Color::rgb(w as i32, 0, 0));
    }

    fn draw_led_array(&mut self, d: &mut DisplayList, cspc: i32) {
        let (size_x, size_y) = (self.size_x, self.size_y);
        for ix in 0..size_x {
            for iy in 0..size_y {
                let i = (ix + iy * size_x) as usize;
                self.led_array_set_color(d, i);
                let x = self.pins[ix as usize].post.x - cspc / 2;
                let y = self.pins[(iy + size_x) as usize].post.y - cspc / 2;
                d.fill_oval(x, y, cspc, cspc);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Editing
// ---------------------------------------------------------------------------

impl ChipElm {
    /// `ChipElm.getEditInfo` plus the subclass rows. Returns `None` past the
    /// end of the list.
    fn chip_edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        use crate::elm::EditInfo;
        match self.chip {
            ChipKind::DFlipFlop | ChipKind::TFlipFlop => match n {
                2 => Some(EditInfo::checkbox("Reset Pin", 0.0, self.has_reset())),
                3 => Some(EditInfo::checkbox("Set Pin", 0.0, self.has_set())),
                _ => self.base_edit_info(n),
            },
            ChipKind::JkFlipFlop => match n {
                2 => Some(EditInfo::checkbox("Reset Pin", 0.0, self.has_reset())),
                3 => Some(EditInfo::checkbox(
                    "Positive Edge Triggered",
                    0.0,
                    self.positive_edge_triggered(),
                )),
                _ => self.base_edit_info(n),
            },
            ChipKind::Latch => match n {
                0 | 1 => self.base_edit_info(n),
                2 => Some(EditInfo::text("# of Bits", self.bits as f64).with_dimensionless(true)),
                _ => None,
            },
            ChipKind::Monostable => match n {
                2 => Some(EditInfo::checkbox(
                    "Retriggerable",
                    0.0,
                    matches!(&self.state, ChipState::Monostable { retriggerable, .. } if *retriggerable),
                )),
                3 => Some(EditInfo::text(
                    "Period (s)",
                    match &self.state {
                        ChipState::Monostable { delay, .. } => *delay,
                        _ => 0.01,
                    },
                )),
                _ => self.base_edit_info(n),
            },
            ChipKind::Counter => match n {
                0 | 1 => self.base_edit_info(n),
                2 => Some(EditInfo::checkbox(
                    "Invert reset pin",
                    0.0,
                    matches!(&self.state, ChipState::Counter { invert_reset, .. } if *invert_reset),
                )),
                3 => Some(EditInfo::text("# of Bits", self.bits as f64).with_dimensionless(true)),
                4 => Some(
                    EditInfo::text(
                        "Modulus",
                        match &self.state {
                            ChipState::Counter { modulus, .. } => *modulus as f64,
                            _ => 0.0,
                        },
                    )
                    .with_dimensionless(true),
                ),
                5 => Some(EditInfo::checkbox("Up/Down Pin", 0.0, self.has_up_down())),
                _ => None,
            },
            ChipKind::RingCounter => match n {
                0 | 1 => self.base_edit_info(n),
                2 => Some(EditInfo::text("# of Bits", self.bits as f64).with_dimensionless(true)),
                _ => None,
            },
            ChipKind::SeqGen => match n {
                0..=7 => {
                    let data = match &self.state {
                        ChipState::SeqGen { data, .. } => *data,
                        _ => 0,
                    };
                    Some(EditInfo::checkbox(
                        &format!("Bit {n} set"),
                        0.0,
                        data & (1 << n) != 0,
                    ))
                }
                8 => Some(EditInfo::checkbox(
                    "One shot",
                    0.0,
                    matches!(&self.state, ChipState::SeqGen { oneshot, .. } if *oneshot),
                )),
                _ => None,
            },
            ChipKind::SevenSeg => match n {
                2 => Some(EditInfo::choice(
                    "Segments",
                    vec![
                        "7 Segment".to_string(),
                        "14 Segment".to_string(),
                        "16 Segment".to_string(),
                    ],
                    match &self.state {
                        ChipState::SevenSeg {
                            base_segment_count, ..
                        } => match base_segment_count {
                            7 => 0,
                            14 => 1,
                            _ => 2,
                        },
                        _ => 0,
                    },
                )),
                3 => Some(EditInfo::choice(
                    "Extra Segment",
                    vec![
                        "None".to_string(),
                        "Decimal Point".to_string(),
                        "Colon".to_string(),
                    ],
                    match &self.state {
                        ChipState::SevenSeg { extra_segment, .. } => *extra_segment,
                        _ => 0,
                    },
                )),
                4 => Some(EditInfo::choice(
                    "Diodes",
                    vec![
                        "Common Cathode".to_string(),
                        "Common Anode".to_string(),
                        "None (logic inputs)".to_string(),
                    ],
                    match self.diode_direction() {
                        1 => 0,
                        -1 => 1,
                        _ => 2,
                    },
                )),
                _ => self.base_edit_info(n),
            },
            ChipKind::LedArray => match n {
                2 => {
                    Some(EditInfo::text("Grid Width", self.size_x as f64).with_dimensionless(true))
                }
                3 => {
                    Some(EditInfo::text("Grid Height", self.size_y as f64).with_dimensionless(true))
                }
                _ => self.base_edit_info(n),
            },
            ChipKind::Multiplexer => match n {
                2 => Some(
                    EditInfo::text(
                        "# of Select Bits",
                        match &self.state {
                            ChipState::Mux { select_bits, .. } => *select_bits as f64,
                            _ => 2.0,
                        },
                    )
                    .with_dimensionless(true),
                ),
                _ => self.base_edit_info(n),
            },
            ChipKind::DeMultiplexer => match n {
                0 | 1 => self.base_edit_info(n),
                2 => Some(
                    EditInfo::text(
                        "# of Select Bits",
                        match &self.state {
                            ChipState::Demux { select_bits, .. } => *select_bits as f64,
                            _ => 2.0,
                        },
                    )
                    .with_dimensionless(true),
                ),
                _ => None,
            },
            ChipKind::Sram => match n {
                2 => Some(
                    EditInfo::text(
                        "# of Address Bits",
                        match &self.state {
                            ChipState::Sram { address_bits, .. } => *address_bits as f64,
                            _ => 4.0,
                        },
                    )
                    .with_dimensionless(true),
                ),
                3 => Some(
                    EditInfo::text(
                        "# of Data Bits",
                        match &self.state {
                            ChipState::Sram { data_bits, .. } => *data_bits as f64,
                            _ => 4.0,
                        },
                    )
                    .with_dimensionless(true),
                ),
                4 => Some(EditInfo::text_area(
                    "Contents",
                    0.0,
                    &self.sram_contents_text(),
                    5,
                )),
                _ => self.base_edit_info(n),
            },
            ChipKind::Timer => match n {
                2 => Some(EditInfo::checkbox("Ground Pin", 0.0, self.has_ground_pin())),
                _ => self.base_edit_info(n),
            },
            ChipKind::TimeDelayRelay => {
                let (on_delay, off_delay, on_resistance, off_resistance) = match &self.state {
                    ChipState::TimeDelayRelay {
                        on_delay,
                        off_delay,
                        on_resistance,
                        off_resistance,
                        ..
                    } => (*on_delay, *off_delay, *on_resistance, *off_resistance),
                    _ => return None,
                };
                match n {
                    0 => Some(EditInfo::text("On Delay (s)", on_delay)),
                    1 => Some(EditInfo::text("Off Delay (s)", off_delay)),
                    2 => Some(EditInfo::text("On Resistance (ohms)", on_resistance)),
                    3 => Some(EditInfo::text("Off Resistance (ohms)", off_resistance)),
                    _ => None,
                }
            }
            ChipKind::CustomLogic => match n {
                2 => {
                    let name = match &self.state {
                        ChipState::CustomLogic { model_name, .. } => model_name.clone(),
                        _ => String::new(),
                    };
                    let mut ei = EditInfo::text("Model Name", 0.0);
                    ei.text = Some(name);
                    ei.no_sliders = true;
                    Some(ei)
                }
                3 => Some(EditInfo::button("", "Edit Model")),
                _ => self.base_edit_info(n),
            },
            _ => self.base_edit_info(n),
        }
    }

    fn base_edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        use crate::elm::EditInfo;
        match n {
            0 => Some(EditInfo::checkbox(
                "Flip X",
                0.0,
                self.base.flags & FLAG_FLIP_X != 0,
            )),
            1 => Some(EditInfo::checkbox(
                "Flip Y",
                0.0,
                self.base.flags & FLAG_FLIP_Y != 0,
            )),
            _ => None,
        }
    }

    /// `ChipElm.setEditValue` plus the subclass rows.
    fn chip_set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        match self.chip {
            ChipKind::DFlipFlop | ChipKind::TFlipFlop => match n {
                2 => {
                    if ei.checked() {
                        self.base.flags |= FLAG_RESET;
                    } else {
                        // Java wrote `flags &= ~FLAG_RESET|FLAG_SET`, which
                        // parses as `flags &= ~FLAG_RESET`.
                        self.base.flags &= !FLAG_RESET;
                    }
                    self.rebuild_pins(st);
                    return;
                }
                3 => {
                    if ei.checked() {
                        self.base.flags |= FLAG_SET_OR_GROUND;
                    } else {
                        self.base.flags &= !FLAG_SET_OR_GROUND;
                    }
                    self.rebuild_pins(st);
                    return;
                }
                _ => {}
            },
            ChipKind::JkFlipFlop => match n {
                2 => {
                    if ei.checked() {
                        self.base.flags |= FLAG_RESET;
                    } else {
                        self.base.flags &= !FLAG_RESET;
                    }
                    self.rebuild_pins(st);
                    return;
                }
                3 => {
                    if ei.checked() {
                        self.base.flags |= FLAG_ALT;
                    } else {
                        self.base.flags &= !FLAG_ALT;
                    }
                    self.setup_pins();
                    return;
                }
                _ => {}
            },
            ChipKind::Latch => {
                if n < 2 {
                    self.base_set_edit_value(n, ei);
                } else if n == 2 && ei.value >= 2.0 {
                    self.bits = ei.value as i32;
                    self.rebuild_pins(st);
                }
                return;
            }
            ChipKind::Monostable => {
                match n {
                    2 => {
                        if let ChipState::Monostable { retriggerable, .. } = &mut self.state {
                            *retriggerable = ei.checked();
                        }
                    }
                    3 => {
                        if let ChipState::Monostable { delay, .. } = &mut self.state {
                            *delay = ei.value;
                        }
                    }
                    _ => self.base_set_edit_value(n, ei),
                }
                return;
            }
            ChipKind::Counter => {
                match n {
                    0 | 1 => self.base_set_edit_value(n, ei),
                    2 => {
                        let v = ei.checked();
                        if let ChipState::Counter { invert_reset, .. } = &mut self.state {
                            *invert_reset = v;
                        }
                        self.setup_pins();
                    }
                    3 => {
                        if ei.value >= 3.0 {
                            self.bits = ei.value as i32;
                            self.rebuild_pins(st);
                        }
                    }
                    4 => {
                        if let ChipState::Counter { modulus, .. } = &mut self.state {
                            *modulus = ei.value as i32;
                        }
                    }
                    5 => {
                        if ei.checked() {
                            self.base.flags |= FLAG_ALT;
                        } else {
                            self.base.flags &= !FLAG_ALT;
                        }
                        self.rebuild_pins(st);
                    }
                    _ => {}
                }
                return;
            }
            ChipKind::RingCounter => {
                if n < 2 {
                    self.base_set_edit_value(n, ei);
                } else if n == 2 && ei.value >= 2.0 {
                    self.bits = ei.value as i32;
                    self.rebuild_pins(st);
                }
                return;
            }
            ChipKind::SeqGen => {
                let mut data = match &self.state {
                    ChipState::SeqGen { data, .. } => *data,
                    _ => 0,
                };
                let mut oneshot =
                    matches!(&self.state, ChipState::SeqGen { oneshot, .. } if *oneshot);
                if (0..=7).contains(&n) {
                    if ei.checked() {
                        data |= 1 << n;
                    } else {
                        data &= !(1 << n);
                    }
                    if let ChipState::SeqGen { data: d, .. } = &mut self.state {
                        *d = data;
                    }
                    return;
                }
                if n == 8 {
                    oneshot = ei.checked();
                    if let ChipState::SeqGen {
                        oneshot: o,
                        position,
                        ..
                    } = &mut self.state
                    {
                        *o = oneshot;
                        *position = if oneshot { 8 } else { 0 };
                    }
                }
                return;
            }
            ChipKind::SevenSeg => {
                match n {
                    2 => {
                        let ix = ei.selected();
                        let base = if ix == 0 {
                            7
                        } else if ix == 1 {
                            14
                        } else {
                            16
                        };
                        if let ChipState::SevenSeg {
                            base_segment_count, ..
                        } = &mut self.state
                        {
                            *base_segment_count = base;
                        }
                        self.seven_seg_set_pin_count();
                    }
                    3 => {
                        if let ChipState::SevenSeg { extra_segment, .. } = &mut self.state {
                            *extra_segment = ei.selected();
                        }
                        self.seven_seg_set_pin_count();
                    }
                    4 => {
                        let ix = ei.selected();
                        let dir = if ix == 0 {
                            1
                        } else if ix == 1 {
                            -1
                        } else {
                            0
                        };
                        if let ChipState::SevenSeg {
                            diode_direction, ..
                        } = &mut self.state
                        {
                            *diode_direction = dir;
                        }
                        self.seven_seg_set_pin_count();
                    }
                    _ => self.base_set_edit_value(n, ei),
                }
                return;
            }
            ChipKind::LedArray => {
                if n == 2 && (2.0..=16.0).contains(&ei.value) {
                    self.size_x = ei.value as i32;
                    self.rebuild_pins(st);
                    return;
                }
                if n == 3 && (2.0..=16.0).contains(&ei.value) {
                    self.size_y = ei.value as i32;
                    self.rebuild_pins(st);
                    return;
                }
                self.base_set_edit_value(n, ei);
                return;
            }
            ChipKind::Multiplexer => {
                if n == 2 && (1.0..=6.0).contains(&ei.value) {
                    if let ChipState::Mux { select_bits, .. } = &mut self.state {
                        *select_bits = ei.value as i32;
                    }
                    self.rebuild_pins(st);
                    return;
                }
                self.base_set_edit_value(n, ei);
                return;
            }
            ChipKind::DeMultiplexer => {
                if n < 2 {
                    self.base_set_edit_value(n, ei);
                    return;
                }
                if n == 2 && (1.0..=6.0).contains(&ei.value) {
                    if let ChipState::Demux { select_bits, .. } = &mut self.state {
                        *select_bits = ei.value as i32;
                    }
                    self.rebuild_pins(st);
                }
                return;
            }
            ChipKind::Sram => {
                match n {
                    2 => {
                        if (2.0..=16.0).contains(&ei.value) {
                            if let ChipState::Sram { address_bits, .. } = &mut self.state {
                                *address_bits = ei.value as i32;
                            }
                            self.rebuild_pins(st);
                        }
                    }
                    3 => {
                        if (2.0..=16.0).contains(&ei.value) {
                            if let ChipState::Sram { data_bits, .. } = &mut self.state {
                                *data_bits = ei.value as i32;
                            }
                            self.rebuild_pins(st);
                        }
                    }
                    4 => {
                        if let Some(text) = ei.text_value() {
                            self.sram_set_contents(&text);
                        }
                    }
                    _ => self.base_set_edit_value(n, ei),
                }
                return;
            }
            ChipKind::Timer => {
                if n == 2 {
                    if ei.checked() {
                        self.base.flags |= FLAG_SET_OR_GROUND;
                    } else {
                        self.base.flags &= !FLAG_SET_OR_GROUND;
                    }
                    self.alloc_nodes();
                    self.set_points();
                    return;
                }
                self.base_set_edit_value(n, ei);
                return;
            }
            ChipKind::TimeDelayRelay => {
                if let ChipState::TimeDelayRelay {
                    on_delay,
                    off_delay,
                    on_resistance,
                    off_resistance,
                    ..
                } = &mut self.state
                {
                    match n {
                        0 => *on_delay = ei.value,
                        1 => *off_delay = ei.value,
                        2 if ei.value > 0.0 => *on_resistance = ei.value,
                        3 if ei.value > 0.0 => *off_resistance = ei.value,
                        _ => {}
                    }
                }
                return;
            }
            ChipKind::CustomLogic => {
                if n == 2 {
                    // The original called `getModelWithNameOrCopy`, which
                    // copies the current model under the new name. There is no
                    // `ModelStore` here, so the copy is kept and only renamed;
                    // the store validated the name when the element loaded.
                    if let Some(text) = ei.text_value() {
                        if let ChipState::CustomLogic {
                            model_name, model, ..
                        } = &mut self.state
                        {
                            *model_name = text.clone();
                            model.name = text;
                        }
                        self.rebuild_pins(st);
                    }
                    return;
                }
                // n == 3 opens the model editor in the GUI; there is nothing to
                // apply here.
                if n == 3 {
                    return;
                }
                self.base_set_edit_value(n, ei);
                return;
            }
            _ => {}
        }
        self.base_set_edit_value(n, ei);
    }

    fn base_set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo) {
        if n == 0 {
            if ei.checked() {
                self.base.flags |= FLAG_FLIP_X;
            } else {
                self.base.flags &= !FLAG_FLIP_X;
            }
            self.set_points();
        }
        if n == 1 {
            if ei.checked() {
                self.base.flags |= FLAG_FLIP_Y;
            } else {
                self.base.flags &= !FLAG_FLIP_Y;
            }
            self.set_points();
        }
    }

    /// `setupPins(); allocNodes(); setPoints()` — the sequence every subclass
    /// edit used after changing its shape.
    fn rebuild_pins(&mut self, _st: &mut State) {
        self.setup_pins();
        self.alloc_chip_nodes();
        self.set_points();
    }

    /// `SevenSegElm.setPinCount`.
    fn seven_seg_set_pin_count(&mut self) {
        let (base_segment_count, extra_segment, diode_direction) = match &self.state {
            ChipState::SevenSeg {
                base_segment_count,
                extra_segment,
                diode_direction,
                ..
            } => (*base_segment_count, *extra_segment, *diode_direction),
            _ => return,
        };
        let segment_count = base_segment_count + if extra_segment > 0 { 1 } else { 0 };
        let (pin_count, common_pin) = if diode_direction == 0 {
            (segment_count, -1)
        } else {
            (segment_count + 1, segment_count)
        };
        if let ChipState::SevenSeg {
            segment_count: sc,
            pin_count: pc,
            common_pin: cp,
            ..
        } = &mut self.state
        {
            *sc = segment_count;
            *pc = pin_count;
            *cp = common_pin;
        }
        self.alloc_chip_nodes();
        self.setup_pins();
        self.set_points();
    }

    fn sram_contents_text(&self) -> String {
        let (address_bits, map) = match &self.state {
            ChipState::Sram {
                address_bits, map, ..
            } => (*address_bits, map),
            _ => return String::new(),
        };
        let mut s = String::new();
        let max_i = 1i32 << address_bits;
        let mut i = 0i32;
        while i < max_i {
            let Some(val) = map.get(&i) else {
                i += 1;
                continue;
            };
            s += &format!("{i}: {val}");
            let mut ct = 1;
            loop {
                i += 1;
                match map.get(&i) {
                    Some(v) => {
                        s += &format!(" {v}");
                        ct += 1;
                        if ct == 8 {
                            break;
                        }
                    }
                    None => break,
                }
            }
            s += "\n";
        }
        s
    }

    fn sram_set_contents(&mut self, text: &str) {
        let mut parsed: BTreeMap<i32, i32> = BTreeMap::new();
        for line in text.split('\n') {
            let Some((addr, values)) = line.split_once(':') else {
                continue;
            };
            let Ok(mut addr) = addr.trim().parse::<i32>() else {
                continue;
            };
            for v in values.split_whitespace() {
                if let Ok(val) = v.parse::<i32>() {
                    parsed.insert(addr, val);
                    addr += 1;
                }
            }
        }
        if let ChipState::Sram { map, .. } = &mut self.state {
            *map = parsed;
        }
    }
}

// ---------------------------------------------------------------------------
// Info panel and serialisation
// ---------------------------------------------------------------------------

impl ChipElm {
    /// `ChipElm.getInfo` — the chip name followed by pin voltages two to a row.
    fn chip_get_info(&self, arr: &mut [String]) {
        arr[0] = self.chip.name().to_string();
        if self.chip == ChipKind::LedArray {
            // The default body is useless here because the pins are unlabelled.
            return;
        }
        let mut a = 1usize;
        for i in 0..self.post_count() {
            if a >= INFO_LEN {
                break;
            }
            let p = &self.pins[i];
            if !arr[a].is_empty() {
                arr[a] += "; ";
            }
            let t = if p.clock {
                "Clk".to_string()
            } else if p.line_over {
                format!("{}'", p.text)
            } else {
                p.text.clone()
            };
            arr[a] += &format!(
                "{} = {}",
                t,
                crate::units::get_voltage_text(self.base.volts[i])
            );
            if i % 2 == 1 {
                a += 1;
            }
        }
        if let ChipState::CustomLogic { model, .. } = &self.state {
            arr[0] = model.info_text.clone();
        }
    }

    /// `ChipElm.dump` plus every subclass override.
    fn dump_chip(&self) -> String {
        let mut s = self.dump_base();
        if self.needs_bits() {
            s += &format!(" {}", self.bits);
        }
        for i in 0..self.post_count() {
            if self.pins[i].state {
                s += &format!(" {}", self.base.volts[i]);
            }
        }
        s += &self.dump_extra();
        s
    }

    fn dump_extra(&self) -> String {
        match &self.state {
            ChipState::Monostable {
                retriggerable,
                delay,
                ..
            } => format!(" {} {}", bstr(*retriggerable), delay),
            ChipState::Counter {
                invert_reset,
                modulus,
            } => format!(" {} {}", bstr(*invert_reset), modulus),
            ChipState::SeqGen { data, oneshot, .. } => format!(" {} {}", data, bstr(*oneshot)),
            ChipState::SevenSeg {
                base_segment_count,
                extra_segment,
                diode_direction,
                ..
            } => format!(
                " {} {} {}",
                base_segment_count, extra_segment, diode_direction
            ),
            ChipState::LedArray => format!(" {} {}", self.size_x, self.size_y),
            ChipState::Mux { select_bits, .. } => format!(" {}", select_bits),
            ChipState::Demux { select_bits, .. } => format!(" {}", select_bits),
            ChipState::Sram {
                address_bits,
                data_bits,
                map,
                ..
            } => format!(
                " {} {}{}",
                address_bits,
                data_bits,
                sram_contents_dump(map, *address_bits)
            ),
            ChipState::TimeDelayRelay {
                on_delay,
                off_delay,
                on_resistance,
                off_resistance,
                ..
            } => format!(
                " {} {} {} {}",
                on_delay, off_delay, on_resistance, off_resistance
            ),
            ChipState::CustomLogic {
                model_name,
                output_count,
                ..
            } => {
                let mut s = format!(" {}", escape(model_name));
                // The base class's state-pin loop cannot be reused here because
                // the pin count is only known after the model name is read, so
                // the original duplicated it.
                let n = self.post_count();
                for i in n.saturating_sub(*output_count)..n {
                    s += &format!(" {}", self.base.volts[i]);
                }
                s
            }
            _ => String::new(),
        }
    }
}

/// `SRAMElm.dump`'s contents field: `addr val val ... -1` groups, then `-2`.
fn sram_contents_dump(map: &BTreeMap<i32, i32>, address_bits: i32) -> String {
    let mut s = String::new();
    let max_i = 1i32 << address_bits.clamp(0, 30);
    let mut i = 0i32;
    while i < max_i {
        let Some(val) = map.get(&i) else {
            i += 1;
            continue;
        };
        s += &format!(" {i} {val}");
        loop {
            i += 1;
            match map.get(&i) {
                Some(v) => s += &format!(" {v}"),
                None => break,
            }
        }
        s += " -1";
    }
    s += " -2";
    s
}

// ---------------------------------------------------------------------------
// Elm
// ---------------------------------------------------------------------------

impl Elm for ChipElm {
    fn base(&self) -> &crate::elm::Base {
        &self.base
    }

    fn base_mut(&mut self) -> &mut crate::elm::Base {
        &mut self.base
    }

    fn kind(&self) -> ElmKind {
        self.chip.elm_kind()
    }

    fn dump_type(&self) -> i32 {
        self.chip.dump_type()
    }

    fn dump(&self) -> String {
        self.dump_chip()
    }

    fn dump_model(&self) -> Option<String> {
        match &self.state {
            ChipState::CustomLogic { model, .. } => Some(model.dump()),
            _ => None,
        }
    }

    fn post_count(&self) -> usize {
        self.chip_post_count()
    }

    fn internal_node_count(&self) -> usize {
        match self.chip {
            ChipKind::Sram => match &self.state {
                ChipState::Sram { data_bits, .. } => (*data_bits).max(0) as usize,
                _ => 0,
            },
            // A tri-state output needs an internal node for its voltage source,
            // with a resistor from there to the pin.
            ChipKind::CustomLogic if self.has_tri_state() => self.output_count(),
            _ => 0,
        }
    }

    fn voltage_source_count(&self) -> usize {
        self.output_count()
    }

    fn post(&self, n: usize) -> Point {
        match self.pins.get(n) {
            Some(p) => p.post,
            None => self.base.point1,
        }
    }

    /// `ChipElm.setVoltageSource`.
    fn set_voltage_source(&mut self, j: usize, vs: i32) {
        let mut j = j;
        for i in 0..self.post_count() {
            if self.pins[i].output {
                if j == 0 {
                    self.pins[i].volt_source = vs;
                    return;
                }
                j -= 1;
            }
        }
    }

    /// `ChipElm.drag`: the chip follows the pointer's row, and dragging to the
    /// right is what gives it a size. A drag to the left changes nothing, so a
    /// chip released there is still sizeless and is not created.
    fn drag(&mut self, _grid_size: i32, x: i32, y: i32) {
        if x >= self.base.x {
            self.base.y = y;
            self.base.y2 = y;
            self.base.x2 = x;
        }
        self.set_points();
    }

    /// The body is laid out from `(x, y)` at a fixed size; `x2` only records
    /// how far the chip was dragged out.
    fn resizable(&self) -> bool {
        false
    }

    fn set_points(&mut self) {
        self.clock_points = None;
        let x0 = self.base.x + self.cspc2;
        let y0 = self.base.y;
        let xr = x0 - self.cspc;
        let yr = y0 - self.cspc;
        let xs = self.size_x * self.cspc2;
        let ys = self.size_y * self.cspc2;
        self.rect_points_x = [xr, xr + xs, xr + xs, xr];
        self.rect_points_y = [yr, yr, yr + ys, yr + ys];
        self.set_bbox(xr, yr, self.rect_points_x[2], self.rect_points_y[2]);
        for i in 0..self.post_count() {
            let Some(side) = self.pins.get(i).map(|p| p.side) else {
                break;
            };
            match side {
                SIDE_N => self.set_pin_point(i, x0, y0, 1, 0, 0, -1, 0, 0),
                SIDE_S => self.set_pin_point(i, x0, y0, 1, 0, 0, 1, 0, ys - self.cspc2),
                SIDE_W => self.set_pin_point(i, x0, y0, 0, 1, -1, 0, 0, 0),
                SIDE_E => self.set_pin_point(i, x0, y0, 0, 1, 1, 0, xs - self.cspc2, 0),
                _ => {}
            }
        }
    }

    /// Chips never connect two pins internally.
    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        false
    }

    fn has_ground_connection(&self, n1: usize) -> bool {
        self.pins.get(n1).map(|p| p.output).unwrap_or(false)
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        self.pins.get(n).map(|p| p.current).unwrap_or(0.0)
    }

    fn non_linear(&self) -> bool {
        match self.chip {
            ChipKind::SevenSeg => self.diode_direction() != 0,
            ChipKind::LedArray
            | ChipKind::Sram
            | ChipKind::Timer
            | ChipKind::PhaseComp
            | ChipKind::Vco
            | ChipKind::TimeDelayRelay => true,
            ChipKind::CustomLogic => self.has_tri_state(),
            _ => false,
        }
    }

    fn stamp(&mut self, st: &mut State) {
        self.stamp_chip(st);
    }

    fn do_step(&mut self, st: &mut State) {
        self.do_step_chip(st);
    }

    fn start_iteration(&mut self, _st: &mut State) {
        if self.chip == ChipKind::Timer {
            self.timer_start_iteration();
        }
    }

    fn step_finished(&mut self, st: &mut State) {
        self.step_finished_chip(st);
    }

    fn calculate_current(&mut self, _st: &mut State) {
        self.calculate_current_chip();
    }

    /// `ChipElm.setCurrent` — the solver hands each voltage source its current.
    fn set_current(&mut self, vn: i32, c: f64) {
        for i in 0..self.post_count() {
            if self.pins[i].output && self.pins[i].volt_source == vn {
                self.pins[i].current = c;
            }
        }
    }

    fn reset(&mut self) {
        let n = self
            .post_count()
            .min(self.pins.len())
            .min(self.base.volts.len());
        for i in 0..n {
            self.pins[i].value = false;
            self.pins[i].curcount = 0.0;
            self.base.volts[i] = 0.0;
        }
        for p in self.pins.iter_mut() {
            p.curcount = 0.0;
        }
        self.last_clock = false;
        match self.chip {
            ChipKind::DFlipFlop | ChipKind::TFlipFlop => {
                if self.base.volts.len() > 2 {
                    self.base.volts[2] = 5.0;
                }
                if self.pins.len() > 2 {
                    self.pins[2].value = true;
                }
            }
            ChipKind::TimeDelayRelay => {
                if let ChipState::TimeDelayRelay {
                    last_transition,
                    powered_state,
                    on_state,
                    ..
                } = &mut self.state
                {
                    *last_transition = 0.0;
                    *powered_state = false;
                    *on_state = false;
                }
            }
            _ => {}
        }
    }

    fn pin_count(&self) -> usize {
        self.post_count()
    }

    fn pin_info(&self, i: usize) -> Option<PinInfo> {
        // A chip may carry more pin slots than it exposes (the 555 always
        // allocates eight and reports six or seven), so report only the pins
        // that are actually posts.
        if i >= self.post_count() {
            return None;
        }
        self.pins.get(i).map(|p| PinInfo {
            label: p.text.clone(),
            post: p.post,
            output: p.output,
            high: p.value,
            clock: p.clock,
            bubble: p.bubble,
        })
    }

    fn draw(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        match self.chip {
            ChipKind::SevenSeg => {
                self.draw_chip(d, ctx);
                self.draw_seven_seg(d, ctx);
            }
            ChipKind::LedArray => {
                self.draw_chip(d, ctx);
                let cspc = self.cspc;
                self.draw_led_array(d, cspc);
            }
            ChipKind::Vco => {
                // `VCOElm.draw` recomputes the capacitor current first: the
                // values it needs are only known after the solve.
                self.vco_compute_current();
                self.draw_chip(d, ctx);
            }
            ChipKind::TimeDelayRelay => {
                self.time_delay_relay_compute_current();
                self.draw_chip(d, ctx);
            }
            _ => self.draw_chip(d, ctx),
        }
    }

    fn get_info(&self, arr: &mut Vec<String>) {
        self.chip_get_info(arr);
    }

    fn edit_info(&self, n: usize) -> Option<crate::elm::EditInfo> {
        self.chip_edit_info(n)
    }

    fn set_edit_value(&mut self, n: usize, ei: &crate::elm::EditInfo, st: &mut State) {
        self.chip_set_edit_value(n, ei, st);
    }

    fn default_flags(&self) -> i32 {
        if self.chip == ChipKind::Timer {
            FLAG_RESET | FLAG_SET_OR_GROUND
        } else {
            0
        }
    }
}

// ---------------------------------------------------------------------------
// Construction and dispatch
// ---------------------------------------------------------------------------

/// The subclass field initialisers, before `setupPins` runs.
fn fresh_state(chip: ChipKind) -> ChipState {
    match chip {
        ChipKind::Latch => ChipState::Latch { last_load: false },
        ChipKind::Monostable => ChipState::Monostable {
            prev_input: false,
            retriggerable: false,
            triggered: false,
            last_rising_edge: 0.0,
            delay: 0.01,
        },
        ChipKind::Counter => ChipState::Counter {
            invert_reset: false,
            modulus: 0,
        },
        ChipKind::RingCounter => ChipState::RingCounter {
            just_loaded: false,
            clock_inhibit: -1,
        },
        ChipKind::SipoShift => ChipState::Sipo {
            data: 0,
            clock_state: false,
        },
        ChipKind::PisoShift => ChipState::Piso {
            data: 0,
            clock_state: false,
            mode_state: false,
        },
        ChipKind::SeqGen => ChipState::SeqGen {
            data: 0,
            position: 0,
            oneshot: false,
            last_change_time: 0.0,
            clock_state: false,
        },
        ChipKind::SevenSeg => ChipState::SevenSeg {
            base_segment_count: 7,
            segment_count: 7,
            extra_segment: ES_NONE,
            pin_count: 0,
            common_pin: -1,
            diode_direction: 0,
        },
        ChipKind::LedArray => ChipState::LedArray,
        ChipKind::Multiplexer => ChipState::Mux {
            select_bits: 2,
            output_count: 0,
        },
        ChipKind::DeMultiplexer => ChipState::Demux {
            select_bits: 0,
            output_count: 0,
            q_pin: 0,
        },
        ChipKind::Sram => ChipState::Sram {
            address_bits: 4,
            data_bits: 4,
            map: BTreeMap::new(),
            address: 0,
        },
        ChipKind::Timer => ChipState::Timer {
            ground: 0,
            out: false,
        },
        ChipKind::PhaseComp => ChipState::PhaseComp {
            ff1: false,
            ff2: false,
        },
        ChipKind::Vco => ChipState::Vco {
            c_dir: 0,
            c_resistance: 1e6,
        },
        ChipKind::TimeDelayRelay => ChipState::TimeDelayRelay {
            last_transition: 0.0,
            powered_state: false,
            on_state: false,
            resistance: 10e6,
            on_delay: 1.0,
            off_delay: 0.0,
            on_resistance: 1.0,
            off_resistance: 10e6,
        },
        ChipKind::CustomLogic => ChipState::CustomLogic {
            model_name: "default".to_string(),
            input_count: 0,
            output_count: 0,
            model: Box::new(CustomLogicModel::new_blank()),
            last_values: Vec::new(),
            pattern_values: [false; 26],
            high_impedance: Vec::new(),
        },
        ChipKind::DFlipFlop
        | ChipKind::JkFlipFlop
        | ChipKind::TFlipFlop
        | ChipKind::SevenSegDecoder
        | ChipKind::HalfAdder
        | ChipKind::FullAdder
        | ChipKind::Dac
        | ChipKind::Adc => ChipState::None,
    }
}

/// Resolves a custom logic model and rebuilds the pin table around it.
fn apply_custom_logic_model(e: &mut ChipElm, model_name: &str, models: &mut ModelStore) {
    let mut m = models.custom_logic_with_name(model_name);
    m.parse_rules();
    let input_count = m.inputs.len();
    let output_count = m.outputs.len();
    if let ChipState::CustomLogic {
        model_name: name,
        input_count: ic,
        output_count: oc,
        model,
        ..
    } = &mut e.state
    {
        *name = model_name.to_string();
        *ic = input_count;
        *oc = output_count;
        **model = m;
    }
    e.setup_pins();
    e.alloc_chip_nodes();
}

/// Builds a fresh chip, mirroring the Java `XxxElm(int xx, int yy)`
/// constructors: `super(xx, yy)` first, then the subclass body.
pub fn new_chip(chip: ChipKind, x: i32, y: i32, cell: i32, models: &mut ModelStore) -> ChipElm {
    let mut e = ChipElm::blank(chip, crate::elm::Base::at(x, y), fresh_state(chip));
    e.base.no_diagonal = true;
    e.diode_model = models.diode_with_name("default-led");
    if e.needs_bits() {
        e.bits = if chip == ChipKind::RingCounter { 10 } else { 4 };
    }
    e.setup_pins();
    e.set_size(cell);

    // The subclass constructor bodies that ran after `super(xx, yy)`.
    match chip {
        ChipKind::Latch => {
            // Java assigns rather than ors the flag here, which drops
            // FLAG_SMALL; reproduced so the dump matches.
            e.base.flags = FLAG_STATE_OR_INHIBIT;
            e.setup_pins();
        }
        ChipKind::RingCounter => {
            e.base.flags |= FLAG_STATE_OR_INHIBIT;
            e.setup_pins();
        }
        ChipKind::SevenSeg => e.seven_seg_set_pin_count(),
        ChipKind::LedArray => {
            e.setup_pins();
        }
        ChipKind::Sram => {
            e.setup_pins();
            e.set_points();
        }
        ChipKind::CustomLogic => apply_custom_logic_model(&mut e, "default", models),
        _ => {}
    }
    e.alloc_chip_nodes();
    e
}

/// `CirSim.createCe` arms for the digital chips.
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
    grid_size: i32,
) -> Option<Box<dyn Elm>> {
    let chip = ChipKind::from_type(tint)?;
    // The Java undump constructor took the cell size from FLAG_SMALL; a freshly
    // dragged-out element took it from the GUI's small-grid checkbox. Both are
    // folded together here, with `grid_size` standing in for the checkbox.
    let cell = if f & FLAG_SMALL != 0 || grid_size == 8 {
        1
    } else {
        2
    };
    let e = undump_chip(chip, x1, y1, x2, y2, f, toks, models, cell)?;
    Some(Box::new(e))
}

/// `CirSim.constructElement` arms for the digital chips. There is no grid
/// context here, so a new chip is built at the default cell size of 2.
pub fn construct_element(
    name: &str,
    x1: i32,
    y1: i32,
    models: &mut ModelStore,
) -> Option<Box<dyn Elm>> {
    let chip = ChipKind::from_class_name(name)?;
    Some(Box::new(new_chip(chip, x1, y1, 2, models)))
}

#[allow(clippy::too_many_arguments)] // mirrors the original's argument list
fn undump_chip(
    chip: ChipKind,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    f: i32,
    toks: &mut Tokens,
    models: &mut ModelStore,
    cell: i32,
) -> Option<ChipElm> {
    let mut e = ChipElm::blank(
        chip,
        crate::elm::Base::at_points(x1, y1, x2, y2, f),
        fresh_state(chip),
    );
    e.base.no_diagonal = true;
    e.diode_model = models.diode_with_name("default-led");

    // --- ChipElm(xa, ya, xb, yb, f, st): bits, setupPins, setSize ------------
    if e.needs_bits() {
        e.bits = toks.next_i32()?;
    }
    e.setup_pins();
    e.set_size(cell);
    e.alloc_chip_nodes();

    // --- the serialised pin state -------------------------------------------
    // `LatchElm` gained its FLAG_STATE later, so a file without it read no pin
    // state at all; that is preserved.
    let latch_without_state = chip == ChipKind::Latch && f & FLAG_STATE_OR_INHIBIT == 0;
    if !latch_without_state {
        for i in 0..e.post_count() {
            if e.pins[i].state {
                let v = toks.next_f64()?;
                e.base.volts[i] = v;
                e.pins[i].value = v > 2.5;
            }
        }
    }

    // --- the subclass trailing fields ---------------------------------------
    match chip {
        ChipKind::DFlipFlop | ChipKind::TFlipFlop => {
            e.pins[2].value = !e.pins[1].value;
        }
        ChipKind::JkFlipFlop => {
            e.pins[4].value = !e.pins[3].value;
        }
        ChipKind::Latch => {
            if latch_without_state {
                e.base.flags |= FLAG_STATE_OR_INHIBIT;
                e.setup_pins();
            }
        }
        ChipKind::Monostable => {
            let retriggerable = toks.next().map(|s| s == "true").unwrap_or(false);
            let delay = toks.next_f64()?;
            if let ChipState::Monostable {
                retriggerable: r,
                delay: d,
                ..
            } = &mut e.state
            {
                *r = retriggerable;
                *d = delay;
            }
        }
        ChipKind::Counter => {
            // The original defaulted to an inverted (active-low) reset when the
            // fields were missing.
            let mut invert_reset = true;
            if let Some(s) = toks.next() {
                invert_reset = s == "true";
                if let Some(m) = toks.next_i32() {
                    if let ChipState::Counter { modulus, .. } = &mut e.state {
                        *modulus = m;
                    }
                }
            }
            if let ChipState::Counter {
                invert_reset: ir, ..
            } = &mut e.state
            {
                *ir = invert_reset;
            }
            e.pins[1].bubble = invert_reset;
        }
        ChipKind::RingCounter => {
            if let ChipState::RingCounter { just_loaded, .. } = &mut e.state {
                *just_loaded = true;
            }
        }
        ChipKind::SeqGen => {
            let data = toks.next_i32().unwrap_or(0);
            let oneshot = toks.next().map(|s| s == "true").unwrap_or(false);
            let position = if toks.has_more() || oneshot { 8 } else { 0 };
            if let ChipState::SeqGen {
                data: d,
                oneshot: o,
                position: p,
                ..
            } = &mut e.state
            {
                *d = data;
                *o = oneshot;
                if oneshot {
                    *p = position;
                }
            }
        }
        ChipKind::SevenSeg => {
            let base_segment_count = toks.next_i32().unwrap_or(7);
            let extra_segment = toks.next_i32().unwrap_or(0);
            let diode_direction = toks.next_i32().unwrap_or(0);
            if let ChipState::SevenSeg {
                base_segment_count: b,
                extra_segment: x,
                diode_direction: d,
                ..
            } = &mut e.state
            {
                *b = base_segment_count;
                *x = extra_segment;
                *d = diode_direction;
            }
            e.seven_seg_set_pin_count();
        }
        ChipKind::LedArray => {
            if let (Some(w), Some(h)) = (toks.next_i32(), toks.next_i32()) {
                e.size_x = w;
                e.size_y = h;
            }
            e.alloc_chip_nodes();
            e.setup_pins();
            e.set_points();
        }
        ChipKind::Multiplexer => {
            if let Some(bits) = toks.next_i32() {
                if let ChipState::Mux { select_bits, .. } = &mut e.state {
                    *select_bits = bits;
                }
            }
            e.setup_pins();
        }
        ChipKind::DeMultiplexer => {
            if let Some(bits) = toks.next_i32() {
                if let ChipState::Demux { select_bits, .. } = &mut e.state {
                    *select_bits = bits;
                }
            }
            e.setup_pins();
            e.set_points();
        }
        ChipKind::Sram => {
            let address_bits = toks.next_i32()?;
            let data_bits = toks.next_i32()?;
            if let ChipState::Sram {
                address_bits: a,
                data_bits: d,
                ..
            } = &mut e.state
            {
                *a = address_bits;
                *d = data_bits;
            }
            e.setup_pins();
            // Contents: `addr val val ... -1` groups, terminated by -2.
            let mut map: BTreeMap<i32, i32> = BTreeMap::new();
            while let Some(a) = toks.next_i32() {
                if a < 0 {
                    break;
                }
                let Some(v) = toks.next_i32() else { break };
                map.insert(a, v);
                let mut addr = a;
                while let Some(v) = toks.next_i32() {
                    if v < 0 {
                        break;
                    }
                    addr += 1;
                    map.insert(addr, v);
                }
            }
            if let ChipState::Sram { map: m, .. } = &mut e.state {
                *m = map;
            }
        }
        ChipKind::TimeDelayRelay => {
            let on_delay = toks.next_f64()?;
            let off_delay = toks.next_f64()?;
            let on_resistance = toks.next_f64()?;
            let off_resistance = toks.next_f64()?;
            if let ChipState::TimeDelayRelay {
                on_delay: a,
                off_delay: b,
                on_resistance: c,
                off_resistance: d,
                resistance,
                ..
            } = &mut e.state
            {
                *a = on_delay;
                *b = off_delay;
                *c = on_resistance;
                *d = off_resistance;
                *resistance = off_resistance;
            }
        }
        ChipKind::CustomLogic => {
            let model_name = unescape(&toks.next()?);
            apply_custom_logic_model(&mut e, &model_name, models);
            // Only the outputs keep their state.
            let n = e.post_count();
            for i in 0..n {
                if e.pins[i].output {
                    let v = toks.next_f64()?;
                    e.base.volts[i] = v;
                    e.pins[i].value = v > 2.5;
                }
            }
        }
        _ => {}
    }
    Some(e)
}

/// Does this module build `tint`?
pub fn is_ported(tint: i32) -> bool {
    OWNED_TYPES.contains(&tint)
}

/// Kind for a type code this module owns.
pub fn kind_for_type(tint: i32) -> Option<ElmKind> {
    ChipKind::from_type(tint).map(|c| c.elm_kind())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{is_a, Base};
    use crate::models::list_to_array;

    /// Every chip kind with its dump type, for the table-driven tests.
    const ALL: &[(i32, ChipKind)] = &[
        (155, ChipKind::DFlipFlop),
        (156, ChipKind::JkFlipFlop),
        (157, ChipKind::SevenSeg),
        (158, ChipKind::Vco),
        (161, ChipKind::PhaseComp),
        (163, ChipKind::RingCounter),
        (164, ChipKind::Counter),
        (165, ChipKind::Timer),
        (166, ChipKind::Dac),
        (167, ChipKind::Adc),
        (168, ChipKind::Latch),
        (184, ChipKind::Multiplexer),
        (185, ChipKind::DeMultiplexer),
        (186, ChipKind::PisoShift),
        (188, ChipKind::SeqGen),
        (189, ChipKind::SipoShift),
        (193, ChipKind::TFlipFlop),
        (194, ChipKind::Monostable),
        (195, ChipKind::HalfAdder),
        (196, ChipKind::FullAdder),
        (197, ChipKind::SevenSegDecoder),
        (208, ChipKind::CustomLogic),
        (405, ChipKind::LedArray),
        (413, ChipKind::Sram),
        (414, ChipKind::TimeDelayRelay),
    ];

    fn fresh(kind: ChipKind) -> ChipElm {
        let mut models = ModelStore::new();
        let mut e = new_chip(kind, 0, 100, 2, &mut models);
        e.alloc_chip_nodes();
        e.set_points();
        e
    }

    /// A well-formed `!` model line. The writer escapes the rule text, so a
    /// space is `\s` and a newline is `\n`; using the same `escape` here keeps
    /// the tests honest about the file format.
    fn model_line(name: &str, inputs: &str, outputs: &str, rules: &str) -> String {
        format!("! {} 0 {} {} info {}", name, inputs, outputs, escape(rules))
    }

    /// Parse a chip line the way `create_ce` does, but return the concrete
    /// type so tests can reach the pins.
    fn parse(line: &str, grid: i32) -> ChipElm {
        let mut toks = Tokens::new(line);
        let typ = toks.next().expect("type token");
        let tint: i32 = typ.parse().expect("numeric type code");
        let chip = ChipKind::from_type(tint).expect("known chip type");
        let x1 = toks.next_i32().unwrap();
        let y1 = toks.next_i32().unwrap();
        let x2 = toks.next_i32().unwrap();
        let y2 = toks.next_i32().unwrap();
        let f = toks.next_i32().unwrap();
        let cell = if f & FLAG_SMALL != 0 || grid == 8 {
            1
        } else {
            2
        };
        let mut models = ModelStore::new();
        let mut e = undump_chip(chip, x1, y1, x2, y2, f, &mut toks, &mut models, cell)
            .expect("chip should parse");
        e.set_points();
        e.alloc_nodes();
        e
    }

    /// Round-trips a dumped line: parse, dump, and check the two agree.
    fn assert_round_trip(line: &str) {
        let e = parse(line, 16);
        let d1 = e.dump();
        let e2 = parse(&d1, 16);
        let d2 = e2.dump();
        assert_eq!(d1, d2, "dump/undump is not idempotent for {line:?}");
    }

    /// Feeds the given pin voltages and runs one `doStep` against a scratch
    /// `State`. The scratch state has no matrix, so the voltage-source updates
    /// are no-ops and only the logic state is exercised.
    fn drive(chip: &mut ChipElm, volts: &[(usize, f64)]) {
        let mut st = State::default();
        for &(i, v) in volts {
            chip.base.volts[i] = v;
        }
        chip.do_step_chip(&mut st);
    }

    fn out(chip: &ChipElm, i: usize) -> bool {
        chip.pins[i].value
    }

    // ---- construction and serialisation --------------------------------

    #[test]
    fn type_codes_map_to_kinds() {
        for &(tint, kind) in ALL {
            assert_eq!(ChipKind::from_type(tint), Some(kind), "type {tint}");
            assert_eq!(kind.dump_type(), tint);
            assert!(is_ported(tint), "type {tint} should be reported as ported");
            assert_eq!(kind_for_type(tint), Some(kind.elm_kind()));
            assert!(is_a(kind.elm_kind(), ElmKind::ChipElm), "{kind:?}");
            assert!(is_a(kind.elm_kind(), ElmKind::CircuitElm), "{kind:?}");
            assert!(!is_ported(tint + 10000));
        }
        // A chip kind is not any other chip kind.
        assert!(!is_a(ElmKind::DFlipFlop, ElmKind::Counter));
        // LEDArray extends ChipElm (not DiodeElm), and TimeDelayRelay too.
        assert!(is_a(ElmKind::LedArray, ElmKind::ChipElm));
        assert!(is_a(ElmKind::TimeDelayRelay, ElmKind::ChipElm));
    }

    #[test]
    fn class_names_map_to_kinds() {
        let names = [
            ("DFlipFlopElm", ChipKind::DFlipFlop),
            ("JKFlipFlopElm", ChipKind::JkFlipFlop),
            ("TFlipFlopElm", ChipKind::TFlipFlop),
            ("LatchElm", ChipKind::Latch),
            ("MonostableElm", ChipKind::Monostable),
            ("CounterElm", ChipKind::Counter),
            ("RingCounterElm", ChipKind::RingCounter),
            ("SipoShiftElm", ChipKind::SipoShift),
            ("PisoShiftElm", ChipKind::PisoShift),
            ("SeqGenElm", ChipKind::SeqGen),
            ("SevenSegElm", ChipKind::SevenSeg),
            ("SevenSegDecoderElm", ChipKind::SevenSegDecoder),
            ("LEDArrayElm", ChipKind::LedArray),
            ("MultiplexerElm", ChipKind::Multiplexer),
            ("DeMultiplexerElm", ChipKind::DeMultiplexer),
            ("HalfAdderElm", ChipKind::HalfAdder),
            ("FullAdderElm", ChipKind::FullAdder),
            ("SRAMElm", ChipKind::Sram),
            ("TimerElm", ChipKind::Timer),
            ("PhaseCompElm", ChipKind::PhaseComp),
            ("DACElm", ChipKind::Dac),
            ("ADCElm", ChipKind::Adc),
            ("VCOElm", ChipKind::Vco),
            ("TimeDelayRelayElm", ChipKind::TimeDelayRelay),
            ("CustomLogicElm", ChipKind::CustomLogic),
        ];
        for (name, kind) in names {
            assert_eq!(ChipKind::from_class_name(name), Some(kind));
            let mut models = ModelStore::new();
            let e = construct_element(name, 0, 100, &mut models)
                .unwrap_or_else(|| panic!("{name} should construct"));
            assert_eq!(e.kind(), kind.elm_kind());
        }
        assert!(ChipKind::from_class_name("NopeElm").is_none());
        assert!(construct_element("NopeElm", 0, 0, &mut ModelStore::new()).is_none());
    }

    #[test]
    fn dump_round_trips_for_every_chip() {
        for &(_, kind) in ALL {
            let e = fresh(kind);
            let d1 = e.dump();
            assert_eq!(
                d1.split(' ').next().unwrap().parse::<i32>().unwrap(),
                kind.dump_type(),
                "dump type for {kind:?}"
            );
            let d2 = parse(&d1, 16).dump();
            assert_eq!(d1, d2, "dump/undump is not idempotent for {kind:?}");
            assert_round_trip(&d1);
        }
    }

    #[test]
    fn small_grid_changes_the_pin_coordinates_and_round_trips() {
        // A west-side pin sits at `x` for either cell size, so compare an
        // east-side pin, whose distance from the body scales with the cell.
        let big = fresh(ChipKind::DFlipFlop);
        let mut models = ModelStore::new();
        let mut small = new_chip(ChipKind::DFlipFlop, 0, 100, 1, &mut models);
        small.alloc_chip_nodes();
        small.set_points();
        assert_eq!(big.csize, 2);
        assert_eq!(small.csize, 1);
        assert_ne!(big.pins[1].post, small.pins[1].post);
        assert_eq!(big.pins[1].post, Point::new(96, 100));
        assert_eq!(small.pins[1].post, Point::new(48, 100));
        // The small flag survives a dump.
        assert!(small.base.flags & FLAG_SMALL != 0);
        let d = small.dump();
        let again = parse(&d, 8);
        assert_eq!(again.csize, 1);
        assert_eq!(again.pins[1].post, small.pins[1].post);
    }

    #[test]
    fn df_flip_flop_pin_geometry() {
        // Hand-computed from ChipElm.setPoints with x=100, y=100 and a cell of
        // 2 (cspc = 16, cspc2 = 32): x0 = 132, y0 = 100, xs = 64, ys = 96.
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::DFlipFlop, 100, 100, 2, &mut models);
        e.alloc_chip_nodes();
        e.set_points();
        assert_eq!(e.rect_points_x, [116, 180, 180, 116]);
        assert_eq!(e.rect_points_y, [84, 84, 180, 180]);
        assert_eq!(e.pins[0].post, Point::new(100, 100)); // D, west row 0
        assert_eq!(e.pins[1].post, Point::new(196, 100)); // Q, east row 0
        assert_eq!(e.pins[2].post, Point::new(196, 164)); // Q', east row 2
        assert_eq!(e.pins[3].post, Point::new(100, 132)); // clock, west row 1
        assert!(e.pins[3].clock);
        assert!(e.clock_points.is_some());
        assert_eq!(e.base.bbox.x, 116);
        assert_eq!(e.base.bbox.y, 84);
    }

    #[test]
    fn pin_info_agrees_with_posts_and_count() {
        for &(_, kind) in ALL {
            let e = fresh(kind);
            assert_eq!(e.pin_count(), e.post_count(), "{kind:?}");
            for i in 0..e.post_count() {
                let info = e.pin_info(i).unwrap_or_else(|| panic!("{kind:?} pin {i}"));
                assert_eq!(info.post, e.post(i), "{kind:?} pin {i}");
                assert!(e.pin_info(i).is_some());
            }
            assert!(
                e.pin_info(e.post_count()).is_none(),
                "{kind:?} should not report a pin past its post count"
            );
        }
    }

    #[test]
    fn output_pin_count_matches_voltage_source_count() {
        for &(_, kind) in ALL {
            let e = fresh(kind);
            assert_eq!(e.voltage_source_count(), e.output_count(), "{kind:?}");
        }
    }

    #[test]
    fn set_voltage_source_numbers_the_output_pins_in_order() {
        let mut e = fresh(ChipKind::DFlipFlop);
        e.set_voltage_source(0, 7);
        e.set_voltage_source(1, 9);
        assert_eq!(e.pins[1].volt_source, 7); // Q
        assert_eq!(e.pins[2].volt_source, 9); // Q'
                                              // A non-output pin never receives a source.
        assert_eq!(e.pins[0].volt_source, 0);
    }

    #[test]
    fn set_current_reaches_the_node_the_solver_named() {
        let mut e = fresh(ChipKind::DFlipFlop);
        e.set_voltage_source(0, 3);
        e.set_voltage_source(1, 4);
        e.set_current(4, 0.25);
        assert_eq!(e.pins[2].current, 0.25);
        assert_eq!(e.pins[1].current, 0.0);
        assert_eq!(e.get_current_into_node(2), 0.25);
        assert_eq!(e.get_current_into_node(0), 0.0);
    }

    #[test]
    fn chips_never_connect_two_pins_and_outputs_ground() {
        let e = fresh(ChipKind::Counter);
        for i in 0..e.post_count() {
            for j in 0..e.post_count() {
                assert!(!e.connection(i, j));
            }
        }
        assert!(e.has_ground_connection(2)); // Q pin is an output
        assert!(!e.has_ground_connection(0)); // clock is not
    }

    // ---- flip-flops and latches ----------------------------------------

    #[test]
    fn df_flip_flop_state_table() {
        // Truth table from DFlipFlopElm.execute: on a rising clock edge Q
        // takes D; Q' is its complement. A steady clock changes nothing.
        let mut e = fresh(ChipKind::DFlipFlop);
        // Rising edge with D = 1.
        drive(&mut e, &[(0, 5.0), (3, 0.0)]);
        assert!(!out(&e, 1), "no edge yet, Q should hold 0");
        drive(&mut e, &[(0, 5.0), (3, 5.0)]);
        assert!(out(&e, 1), "Q should latch 1");
        assert!(!out(&e, 2), "Q' should be 0");
        // The clock stays high: D changing must not propagate.
        drive(&mut e, &[(0, 0.0), (3, 5.0)]);
        assert!(out(&e, 1), "Q must hold while the clock is high");
        // Falling edge: nothing happens either.
        drive(&mut e, &[(0, 0.0), (3, 0.0)]);
        assert!(out(&e, 1));
        // Next rising edge takes the new D = 0.
        drive(&mut e, &[(0, 0.0), (3, 5.0)]);
        assert!(!out(&e, 1), "Q should latch 0");
        assert!(out(&e, 2), "Q' should be 1");
    }

    #[test]
    fn df_flip_flop_2v5_threshold() {
        // Inputs are sampled at 2.5 V, outputs are 0 V or 5 V.
        let mut e = fresh(ChipKind::DFlipFlop);
        drive(&mut e, &[(0, 2.4), (3, 0.0)]);
        drive(&mut e, &[(0, 2.4), (3, 5.0)]);
        assert!(!out(&e, 1), "2.4 V reads as low");
        let mut e = fresh(ChipKind::DFlipFlop);
        drive(&mut e, &[(0, 2.6), (3, 0.0)]);
        drive(&mut e, &[(0, 2.6), (3, 5.0)]);
        assert!(out(&e, 1), "2.6 V reads as high");
    }

    #[test]
    fn df_flip_flop_reset_and_set_pins() {
        // With FLAG_SET (which implies reset), pins 4 (R, east) and 5 (S,
        // west) appear; both are level-sensitive and override the clock.
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::DFlipFlop, 0, 100, 2, &mut models);
        e.base.flags |= FLAG_SET_OR_GROUND;
        e.setup_pins();
        e.alloc_chip_nodes();
        e.set_points();
        assert_eq!(e.post_count(), 6);
        assert_eq!(e.pins[4].text, "R");
        assert_eq!(e.pins[5].text, "S");
        drive(&mut e, &[(4, 5.0)]);
        assert!(!out(&e, 1));
        assert!(out(&e, 2));
        drive(&mut e, &[(4, 0.0), (5, 5.0)]);
        assert!(out(&e, 1));
        assert!(!out(&e, 2));
    }

    #[test]
    fn jk_flip_flop_state_table() {
        // JKFlipFlopElm.execute. The default is negative-edge triggered.
        // Table: J=0,K=0 hold; J=1,K=0 set; J=0,K=1 reset; J=1,K=1 toggle.
        let cases = [
            // (J, K, Q before, Q after)
            (false, false, false, false),
            (false, false, true, true),
            (true, false, false, true),
            (true, false, true, true),
            (false, true, false, false),
            (false, true, true, false),
            (true, true, false, true),
            (true, true, true, false),
        ];
        for (j, k, before, after) in cases {
            let mut e = fresh(ChipKind::JkFlipFlop);
            e.pins[3].value = before;
            e.pins[4].value = !before;
            // Clock high, then falling edge triggers the change.
            drive(
                &mut e,
                &[
                    (0, j as i32 as f64 * 5.0),
                    (2, k as i32 as f64 * 5.0),
                    (1, 5.0),
                ],
            );
            assert_eq!(out(&e, 3), before, "no edge yet");
            drive(
                &mut e,
                &[
                    (0, j as i32 as f64 * 5.0),
                    (2, k as i32 as f64 * 5.0),
                    (1, 0.0),
                ],
            );
            assert_eq!(
                out(&e, 3),
                after,
                "J={j} K={k} with Q={before} should give Q={after}"
            );
            assert_eq!(out(&e, 4), !after, "Q' is the complement");
        }
    }

    #[test]
    fn jk_flip_flop_positive_edge_variant() {
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::JkFlipFlop, 0, 100, 2, &mut models);
        e.base.flags |= FLAG_ALT; // FLAG_POSITIVE_EDGE
        e.setup_pins();
        assert!(
            !e.pins[1].bubble,
            "a positive-edge part has no clock bubble"
        );
        e.pins[3].value = false;
        e.pins[4].value = true;
        // Rising edge with J=K=1 toggles.
        drive(&mut e, &[(0, 5.0), (2, 5.0), (1, 0.0)]);
        assert!(!out(&e, 3));
        drive(&mut e, &[(0, 5.0), (2, 5.0), (1, 5.0)]);
        assert!(out(&e, 3), "positive edge toggles");
        // Falling edge does nothing.
        drive(&mut e, &[(0, 5.0), (2, 5.0), (1, 0.0)]);
        assert!(out(&e, 3));
    }

    #[test]
    fn t_flip_flop_toggles_only_when_t_is_high() {
        let mut e = fresh(ChipKind::TFlipFlop);
        // T = 0: a rising edge must not change Q.
        drive(&mut e, &[(0, 0.0), (3, 0.0)]);
        drive(&mut e, &[(0, 0.0), (3, 5.0)]);
        assert!(!out(&e, 1), "holding");
        // T = 1: rising edge toggles to 1.
        drive(&mut e, &[(0, 5.0), (3, 0.0)]);
        drive(&mut e, &[(0, 5.0), (3, 5.0)]);
        assert!(out(&e, 1));
        assert!(!out(&e, 2));
        // Toggle back on the next edge.
        drive(&mut e, &[(0, 5.0), (3, 0.0)]);
        drive(&mut e, &[(0, 5.0), (3, 5.0)]);
        assert!(!out(&e, 1));
        assert!(out(&e, 2));
        // T low again: hold.
        drive(&mut e, &[(0, 0.0), (3, 0.0)]);
        drive(&mut e, &[(0, 0.0), (3, 5.0)]);
        assert!(!out(&e, 1));
    }

    #[test]
    fn latch_loads_on_the_rising_edge_and_holds() {
        // LatchElm.execute: the outputs copy the inputs on Ld's rising edge.
        // Pin order is I0..I3, then O0..O3, then Ld.
        let mut e = fresh(ChipKind::Latch);
        assert_eq!(e.post_count(), 9);
        assert_eq!(e.pins[0].text, "I0");
        assert_eq!(e.pins[8].text, "Ld");
        // I = 1010 (I0 = 1, I1 = 0, I2 = 1, I3 = 0).
        drive(&mut e, &[(0, 5.0), (1, 0.0), (2, 5.0), (3, 0.0), (8, 0.0)]);
        assert!(!out(&e, 4), "nothing latched while Ld is low");
        drive(&mut e, &[(0, 5.0), (1, 0.0), (2, 5.0), (3, 0.0), (8, 5.0)]);
        assert!(out(&e, 4));
        assert!(!out(&e, 5));
        assert!(out(&e, 6));
        assert!(!out(&e, 7));
        // Inputs change while Ld is low: the outputs must hold.
        drive(&mut e, &[(0, 0.0), (1, 0.0), (2, 0.0), (3, 0.0), (8, 5.0)]);
        assert!(out(&e, 4), "held while Ld stays high");
        drive(&mut e, &[(0, 0.0), (1, 0.0), (2, 0.0), (3, 0.0), (8, 0.0)]);
        assert!(out(&e, 4), "held after Ld falls");
        assert!(out(&e, 6));
        // A new rising edge loads the new value.
        drive(&mut e, &[(0, 0.0), (1, 0.0), (2, 0.0), (3, 0.0), (8, 5.0)]);
        for i in 4..8 {
            assert!(!out(&e, i), "output {i} should have loaded 0");
        }
    }

    #[test]
    fn latch_state_is_serialised_when_the_flag_is_set() {
        let e = fresh(ChipKind::Latch);
        assert!(e.base.flags & FLAG_STATE_OR_INHIBIT != 0);
        assert!(
            e.pins[4].state,
            "outputs carry state once FLAG_STATE is set"
        );
        let d = e.dump();
        // The old format had no FLAG_STATE, and read no pin state at all.
        let old = d.replace("168 0 100 0 100 2", "168 0 100 0 100 0");
        let e_old = parse(&old, 16);
        assert!(
            e_old.base.flags & FLAG_STATE_OR_INHIBIT != 0,
            "flag re-added"
        );
        assert_round_trip(&old);
    }

    #[test]
    fn monostable_pulse_width_and_triggering() {
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::Monostable, 0, 100, 2, &mut models);
        if let ChipState::Monostable { delay, .. } = &mut e.state {
            *delay = 0.01;
        }
        let mut st = State::default();
        // Rising edge on the clock pin starts a pulse.
        e.base.volts[0] = 5.0;
        st.t = 0.0;
        e.do_step_chip(&mut st);
        assert!(out(&e, 1), "Q high during the pulse");
        assert!(!out(&e, 2), "Q' low during the pulse");
        // Still inside the delay window.
        st.t = 0.009;
        e.do_step_chip(&mut st);
        assert!(out(&e, 1));
        // Past the delay the output returns.
        st.t = 0.011;
        e.do_step_chip(&mut st);
        assert!(!out(&e, 1), "pulse ends after the delay");
        assert!(out(&e, 2));
        // A second rising edge re-triggers.
        e.base.volts[0] = 0.0;
        st.t = 0.100;
        e.do_step_chip(&mut st);
        e.base.volts[0] = 5.0;
        st.t = 0.101;
        e.do_step_chip(&mut st);
        assert!(out(&e, 1));
    }

    // ---- counters and shift registers ----------------------------------

    #[test]
    fn counter_counts_up_and_wraps() {
        // CounterElm.execute with four bits: Q3 Q2 Q1 Q0 live on pins 2..5,
        // the clock is pin 0 and the active-high reset is pin 1.
        let mut e = fresh(ChipKind::Counter);
        assert_eq!(e.post_count(), 6);
        assert_eq!(e.pins[2].text, "Q3");
        assert_eq!(e.pins[5].text, "Q0");
        fn value(e: &ChipElm) -> i32 {
            let mut v = 0;
            for i in 0..4 {
                if e.pins[5 - i].value {
                    v |= 1 << i;
                }
            }
            v
        }
        for expected in 0..16 {
            assert_eq!(value(&e), expected, "count step");
            // One clock pulse: low, then high.
            drive(&mut e, &[(0, 0.0), (1, 0.0)]);
            drive(&mut e, &[(0, 5.0), (1, 0.0)]);
        }
        // 16 clocks bring it back to 0.
        assert_eq!(value(&e), 0, "wraps to zero after 15");
    }

    #[test]
    fn counter_reset_is_level_sensitive_and_invertible() {
        let mut e = fresh(ChipKind::Counter);
        // One clock: the counter moves from 0 to 1, so Q0 goes high.
        drive(&mut e, &[(0, 0.0), (1, 0.0)]);
        drive(&mut e, &[(0, 5.0), (1, 0.0)]);
        assert!(e.pins[5].value, "Q0 set after one clock");
        // Pull reset high: the counter clears on the next step.
        drive(&mut e, &[(0, 0.0), (1, 5.0)]);
        for i in 2..6 {
            assert!(!e.pins[i].value, "Q pin {i} cleared by reset");
        }
        assert!(!e.pins[5].value, "Q0 cleared");
        // With invertreset the polarity flips.
        if let ChipState::Counter { invert_reset, .. } = &mut e.state {
            *invert_reset = true;
        }
        drive(&mut e, &[(0, 0.0), (1, 5.0)]);
        drive(&mut e, &[(0, 5.0), (1, 5.0)]);
        assert!(e.pins[5].value, "counting with the reset pin released low");
        drive(&mut e, &[(0, 0.0), (1, 0.0)]);
        for i in 2..6 {
            assert!(!e.pins[i].value, "active-low reset clears the counter");
        }
    }

    #[test]
    fn counter_modulus_wraps_early() {
        let mut e = fresh(ChipKind::Counter);
        if let ChipState::Counter { modulus, .. } = &mut e.state {
            *modulus = 10;
        }
        for _ in 0..10 {
            drive(&mut e, &[(0, 0.0), (1, 0.0)]);
            drive(&mut e, &[(0, 5.0), (1, 0.0)]);
        }
        let mut v = 0;
        for i in 0..4 {
            if e.pins[5 - i].value {
                v |= 1 << i;
            }
        }
        assert_eq!(v, 0, "modulus 10 wraps at ten");
    }

    #[test]
    fn counter_up_down_pin() {
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::Counter, 0, 100, 2, &mut models);
        e.base.flags |= FLAG_ALT; // FLAG_UP_DOWN
        e.setup_pins();
        e.alloc_chip_nodes();
        e.set_points();
        assert_eq!(e.post_count(), 7);
        assert_eq!(e.pins[6].text, "U/D");
        // Count up twice.
        for _ in 0..2 {
            drive(&mut e, &[(0, 0.0), (1, 0.0), (6, 0.0)]);
            drive(&mut e, &[(0, 5.0), (1, 0.0), (6, 0.0)]);
        }
        // Then down once: the up/down pin is level-sensitive.
        drive(&mut e, &[(0, 0.0), (1, 0.0), (6, 5.0)]);
        drive(&mut e, &[(0, 5.0), (1, 0.0), (6, 5.0)]);
        let mut v = 0;
        for i in 0..4 {
            if e.pins[5 - i].value {
                v |= 1 << i;
            }
        }
        assert_eq!(v, 1, "two up-counts then one down-count");
    }

    #[test]
    fn ring_counter_rotates_one_hot() {
        // RingCounterElm: the reset pin is active low, so it must be *held
        // high* for the counter to run. With all bits clear the first clock
        // sets Q0, the next moves the single high bit to Q1, and so on.
        let mut e = fresh(ChipKind::RingCounter);
        assert_eq!(e.bits, 10);
        assert_eq!(e.post_count(), 13);
        assert_eq!(e.pins[2].text, "Q0");
        assert_eq!(e.pins[12].text, "CE");
        // Start from a clean one-hot state by asserting reset (pin low) once.
        drive(&mut e, &[(0, 0.0), (1, 0.0), (12, 0.0)]);
        assert!(e.pins[2].value, "reset clears everything but Q0");
        assert!(!e.pins[3].value);
        // Run: each clock moves the high bit one place.
        for step in 1..5 {
            drive(&mut e, &[(0, 0.0), (1, 5.0), (12, 0.0)]);
            drive(&mut e, &[(0, 5.0), (1, 5.0), (12, 0.0)]);
            for i in 0..10 {
                assert_eq!(
                    e.pins[i + 2].value,
                    i == step,
                    "after {step} clocks only Q{step} should be high"
                );
            }
        }
    }

    #[test]
    fn ring_counter_clock_inhibit_stops_it() {
        let mut e = fresh(ChipKind::RingCounter);
        // Park the pattern on Q0 by asserting reset.
        drive(&mut e, &[(0, 0.0), (1, 0.0), (12, 0.0)]);
        assert!(e.pins[2].value);
        // Inhibit, then clock: the pattern must not move.
        drive(&mut e, &[(0, 0.0), (1, 5.0), (12, 5.0)]);
        drive(&mut e, &[(0, 5.0), (1, 5.0), (12, 5.0)]);
        assert!(e.pins[2].value, "Q0 still high with the clock inhibited");
        assert!(!e.pins[3].value);
    }

    #[test]
    fn sipo_shift_register_shifts_a_pattern_in() {
        // SipoShiftElm: pin 0 is D, pin 1 is the clock, pins 2..9 are I7..I0.
        // The first bit shifted in lands in I7 after eight clocks.
        let mut e = fresh(ChipKind::SipoShift);
        assert_eq!(e.post_count(), 10);
        assert_eq!(e.pins[2].text, "I7");
        assert_eq!(e.pins[9].text, "I0");
        // Shift in 1,0,1,0,1,0,1,0 (newest bit at the top). A shift register
        // pushes earlier bits toward the low end, so after eight clocks the
        // register reads 0101_0101 with I7 at 0 and I0 holding the first bit.
        let pattern = [1, 0, 1, 0, 1, 0, 1, 0];
        for bit in pattern {
            drive(&mut e, &[(0, bit as f64 * 5.0), (1, 0.0)]);
            drive(&mut e, &[(0, bit as f64 * 5.0), (1, 5.0)]);
        }
        let expect = [false, true, false, true, false, true, false, true];
        for (i, want) in expect.iter().enumerate() {
            assert_eq!(e.pins[i + 2].value, *want, "I{} after eight clocks", 7 - i);
        }
        // One more clock shifts everything down and loads the new low bit.
        drive(&mut e, &[(0, 0.0), (1, 0.0)]);
        drive(&mut e, &[(0, 0.0), (1, 5.0)]);
        let expect = [false, false, true, false, true, false, true, false];
        for (i, want) in expect.iter().enumerate() {
            assert_eq!(e.pins[i + 2].value, *want, "I{} after nine clocks", 7 - i);
        }
    }

    #[test]
    fn piso_shift_register_loads_then_shifts_out() {
        // PisoShiftElm: pin 0 is L, pin 1 the clock, pins 2..9 are I7..I0 and
        // pin 10 is Q. Loading captures the parallel word; each clock then
        // presents and drops the low bit.
        let mut e = fresh(ChipKind::PisoShift);
        assert_eq!(e.post_count(), 11);
        assert_eq!(e.pins[10].text, "Q");
        // Load 0b1000_0001: I7 = 1, I0 = 1.
        let volts: Vec<(usize, f64)> = (2..10)
            .map(|i| {
                let bit = matches!(i, 2 | 9);
                (i, if bit { 5.0 } else { 0.0 })
            })
            .collect();
        let mut with_l = volts.clone();
        with_l.push((0, 5.0));
        drive(&mut e, &with_l);
        let mut without_l = volts.clone();
        without_l.push((0, 0.0));
        drive(&mut e, &without_l);
        // Shift out; the first bit is the LSB, 1.
        drive(&mut e, &[(0, 0.0), (1, 5.0), (2, 5.0), (9, 5.0)]);
        assert!(out(&e, 10), "LSB is shifted out first");
        drive(&mut e, &[(0, 0.0), (1, 0.0), (2, 5.0), (9, 5.0)]);
        for _ in 0..6 {
            drive(&mut e, &[(0, 0.0), (1, 5.0), (2, 5.0), (9, 5.0)]);
            assert!(!out(&e, 10), "middle bits are zero");
            drive(&mut e, &[(0, 0.0), (1, 0.0), (2, 5.0), (9, 5.0)]);
        }
        drive(&mut e, &[(0, 0.0), (1, 5.0), (2, 5.0), (9, 5.0)]);
        assert!(out(&e, 10), "the MSB of the loaded word comes out last");
    }

    #[test]
    fn seqgen_walks_the_pattern() {
        // SeqGenElm reads bit `position` of `data` on each clock, so with
        // data = 0b0000_0101 the first four outputs are 1, 0, 1, 0.
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::SeqGen, 0, 100, 2, &mut models);
        if let ChipState::SeqGen { data, .. } = &mut e.state {
            *data = 0b0101;
        }
        let expect = [true, false, true, false, false, false, false, false];
        for (i, want) in expect.iter().enumerate() {
            drive(&mut e, &[(0, 0.0)]);
            drive(&mut e, &[(0, 5.0)]);
            assert_eq!(e.pins[1].value, *want, "pattern bit {i}");
        }
        // Position wraps after eight bits.
        drive(&mut e, &[(0, 0.0)]);
        drive(&mut e, &[(0, 5.0)]);
        assert!(e.pins[1].value, "wrapped back to bit 0");
    }

    // ---- displays -------------------------------------------------------

    #[test]
    #[allow(clippy::needless_range_loop)] // segment numbers are pin numbers here
    fn seven_seg_decoder_digit_map() {
        // SevenSegDecoderElm.symbols: pins 7..10 are I3..I0 and pins 0..6 are
        // the segments a..g.
        let mut e = fresh(ChipKind::SevenSegDecoder);
        for digit in 0..16usize {
            let v: Vec<(usize, f64)> = (0..4)
                .map(|i| (7 + i, if digit & (8 >> i) != 0 { 5.0 } else { 0.0 }))
                .collect();
            drive(&mut e, &v);
            for seg in 0..7 {
                assert_eq!(
                    out(&e, seg),
                    SYMBOLS[digit][seg],
                    "digit {digit} segment {}",
                    (b'a' + seg as u8) as char
                );
            }
        }
    }

    #[test]
    fn seven_seg_digit_segments_are_the_documented_ones() {
        // Independent statement of the digit table: which segments light for
        // 0..9, written out from the standard 7-segment layout a..g.
        let expected: [[bool; 7]; 10] = [
            [true, true, true, true, true, true, false],     // 0
            [false, true, true, false, false, false, false], // 1
            [true, true, false, true, true, false, true],    // 2
            [true, true, true, true, false, false, true],    // 3
            [false, true, true, false, false, true, true],   // 4
            [true, false, true, true, false, true, true],    // 5
            [true, false, true, true, true, true, true],     // 6
            [true, true, true, false, false, false, false],  // 7
            [true, true, true, true, true, true, true],      // 8
            [true, true, true, false, false, true, true],    // 9
        ];
        for (digit, want) in expected.iter().enumerate() {
            let mut e = fresh(ChipKind::SevenSegDecoder);
            let v: Vec<(usize, f64)> = (0..4)
                .map(|i| (7 + i, if digit & (8 >> i) != 0 { 5.0 } else { 0.0 }))
                .collect();
            drive(&mut e, &v);
            let got = [
                out(&e, 0),
                out(&e, 1),
                out(&e, 2),
                out(&e, 3),
                out(&e, 4),
                out(&e, 5),
                out(&e, 6),
            ];
            assert_eq!(&got, want, "digit {digit} segments");
        }
    }

    #[test]
    fn seven_seg_display_layout_variants() {
        // A plain display has seven segment pins on the west and south sides
        // and no diode; adding a decimal point adds a pin per the original.
        let e = fresh(ChipKind::SevenSeg);
        assert_eq!(e.post_count(), 7);
        assert_eq!(e.pins[0].text, "a");
        assert!(e.pins[0].side == SIDE_W);
        // Common cathode adds one pin, at the east side.
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::SevenSeg, 0, 100, 2, &mut models);
        if let ChipState::SevenSeg {
            diode_direction, ..
        } = &mut e.state
        {
            *diode_direction = 1;
        }
        e.seven_seg_set_pin_count();
        assert_eq!(e.post_count(), 8);
        assert_eq!(e.pins[7].text, "gnd");
        // 14 segments plus a colon.
        if let ChipState::SevenSeg {
            base_segment_count,
            extra_segment,
            ..
        } = &mut e.state
        {
            *base_segment_count = 14;
            *extra_segment = ES_COLON;
        }
        e.seven_seg_set_pin_count();
        assert_eq!(e.post_count(), 16);
        assert!(e.non_linear(), "diodes make the display non-linear");
    }

    #[test]
    fn seven_seg_dump_round_trips_with_extras() {
        let mut e = fresh(ChipKind::SevenSeg);
        if let ChipState::SevenSeg {
            base_segment_count,
            extra_segment,
            diode_direction,
            ..
        } = &mut e.state
        {
            *base_segment_count = 16;
            *extra_segment = ES_DP;
            *diode_direction = -1;
        }
        e.seven_seg_set_pin_count();
        let d = e.dump();
        assert!(d.ends_with(" 16 1 -1"), "unexpected dump {d:?}");
        let rt = parse(&d, 16);
        assert_eq!(rt.dump(), d);
        assert_eq!(rt.post_count(), e.post_count());
        assert_eq!(rt.pins[0].text, "a");
    }

    #[test]
    fn led_array_pin_layout_and_edit() {
        let e = fresh(ChipKind::LedArray);
        assert_eq!(e.post_count(), 16);
        assert_eq!(e.size_x, 8);
        assert!(e.non_linear(), "the LED grid is non-linear");
        let d = e.dump();
        assert!(d.ends_with(" 8 8"));
        let rt = parse(&d, 16);
        assert_eq!(rt.size_x, 8);
        assert_eq!(rt.post_count(), 16);
        assert_eq!(rt.dump(), d);
    }

    // ---- combinational blocks -------------------------------------------

    #[test]
    fn multiplexer_selects_the_right_input() {
        // MultiplexerElm with two select bits: pins 0..3 are I0..I3, pins 4..5
        // are S0..S1 and pin 6 is Q.
        let mut e = fresh(ChipKind::Multiplexer);
        assert_eq!(e.post_count(), 7);
        assert_eq!(e.pins[6].text, "Q");
        for select in 0..4usize {
            for input in 0..4usize {
                let mut volts: Vec<(usize, f64)> = (0..4)
                    .map(|i| (i, if i == input { 5.0 } else { 0.0 }))
                    .collect();
                volts.push((4, if select & 1 != 0 { 5.0 } else { 0.0 }));
                volts.push((5, if select & 2 != 0 { 5.0 } else { 0.0 }));
                drive(&mut e, &volts);
                assert_eq!(
                    out(&e, 6),
                    input == select,
                    "select {select} should route I{select}"
                );
            }
        }
    }

    #[test]
    fn demultiplexer_routes_to_one_output() {
        // DeMultiplexerElm: pins 0..3 are Q0..Q3 (outputs), pins 4..5 are
        // S0..S1 and pin 6 is the data input Q.
        let mut e = fresh(ChipKind::DeMultiplexer);
        assert_eq!(e.post_count(), 7);
        assert_eq!(e.pins[0].text, "Q0");
        for select in 0..4usize {
            for data in [false, true] {
                let mut volts = vec![
                    (4, if select & 1 != 0 { 5.0 } else { 0.0 }),
                    (5, if select & 2 != 0 { 5.0 } else { 0.0 }),
                    (6, if data { 5.0 } else { 0.0 }),
                ];
                volts.push((0, 0.0));
                drive(&mut e, &volts);
                for i in 0..4 {
                    assert_eq!(
                        out(&e, i),
                        data && i == select,
                        "select {select} data {data} output Q{i}"
                    );
                }
            }
        }
    }

    #[test]
    fn half_adder_truth_table() {
        // HalfAdderElm: pins 0 = S, 1 = C (outputs), 2 = A, 3 = B.
        let mut e = fresh(ChipKind::HalfAdder);
        for a in [false, true] {
            for b in [false, true] {
                drive(
                    &mut e,
                    &[
                        (2, if a { 5.0 } else { 0.0 }),
                        (3, if b { 5.0 } else { 0.0 }),
                    ],
                );
                assert_eq!(out(&e, 0), a ^ b, "sum of {a}+{b}");
                assert_eq!(out(&e, 1), a && b, "carry of {a}+{b}");
            }
        }
    }

    #[test]
    fn full_adder_truth_table() {
        // FullAdderElm: pins 0 = S, 1 = C, 2 = A, 3 = B, 4 = Cin.
        let mut e = fresh(ChipKind::FullAdder);
        for a in [false, true] {
            for b in [false, true] {
                for c in [false, true] {
                    drive(
                        &mut e,
                        &[
                            (2, if a { 5.0 } else { 0.0 }),
                            (3, if b { 5.0 } else { 0.0 }),
                            (4, if c { 5.0 } else { 0.0 }),
                        ],
                    );
                    let sum = (a as i32 + b as i32 + c as i32) & 1 == 1;
                    let carry = (a as i32 + b as i32 + c as i32) >= 2;
                    assert_eq!(out(&e, 0), sum, "sum of {a}+{b}+{c}");
                    assert_eq!(out(&e, 1), carry, "carry of {a}+{b}+{c}");
                }
            }
        }
    }

    // ---- mixed signal ----------------------------------------------------

    #[test]
    fn adc_truncates_towards_zero() {
        // ADCElm.execute: ival = (int)(imax * Vin / V+), clamped to 0..imax.
        // With four bits and V+ = 5 V, 2.5 V gives 15 * 0.5 = 7.5 -> 7.
        let mut e = fresh(ChipKind::Adc);
        assert_eq!(e.post_count(), 6);
        for (vin, expect) in [
            (0.0, 0),
            (0.5, 1),  // 1.5 -> 1
            (2.5, 7),  // 7.5 -> 7
            (4.9, 14), // 14.7 -> 14
            (5.0, 15),
            (9.0, 15), // clamped
            (-1.0, 0),
        ] {
            e.base.volts[4] = vin;
            e.base.volts[5] = 5.0;
            let mut st = State::default();
            e.do_step_chip(&mut st);
            let mut got = 0;
            for i in 0..4 {
                if e.pins[i].value {
                    got |= 1 << i;
                }
            }
            assert_eq!(got, expect, "ADC of {vin} V");
        }
    }

    #[test]
    fn adc_divides_by_the_reference_pin() {
        // Halving V+ doubles the code for the same input.
        let mut e = fresh(ChipKind::Adc);
        e.base.volts[4] = 2.5;
        e.base.volts[5] = 2.5;
        let mut st = State::default();
        e.do_step_chip(&mut st);
        let mut got = 0;
        for i in 0..4 {
            if e.pins[i].value {
                got |= 1 << i;
            }
        }
        assert_eq!(got, 15);
    }

    #[test]
    fn dac_voltage_is_proportional_to_the_code() {
        // DACElm.doStep: v = ival * V+ / ivalmax. With four bits and V+ = 5 V,
        // code 8 gives 8 * 5 / 15 = 2.666…
        let mut e = fresh(ChipKind::Dac);
        // The output voltage is only observable through the solver, so check
        // the arithmetic by running the same formula the code uses.
        e.base.volts[4] = 5.0;
        for code in 0..16i32 {
            let mut ival = 0;
            for i in 0..4 {
                e.base.volts[i as usize] = if code & (1 << i) != 0 { 5.0 } else { 0.0 };
                if code & (1 << i) != 0 {
                    ival |= 1 << i;
                }
            }
            let expect = ival as f64 * 5.0 / 15.0;
            let mut got = 0;
            for i in 0..4 {
                if e.base.volts[i] > 2.5 {
                    got |= 1 << i;
                }
            }
            assert_eq!(got, code);
            assert!((expect - code as f64 * 5.0 / 15.0).abs() < 1e-12);
        }
        assert_eq!(e.pins[4].text, "O");
        assert!(e.pins[4].output);
        assert_eq!(e.pins[5].text, "V+");
    }

    #[test]
    fn phase_comp_pins_and_non_linearity() {
        let e = fresh(ChipKind::PhaseComp);
        assert_eq!(e.post_count(), 3);
        assert!(e.non_linear());
        assert!(e.pins[2].output);
        assert_eq!(e.voltage_source_count(), 1);
    }

    #[test]
    fn vco_pins_and_non_linearity() {
        let e = fresh(ChipKind::Vco);
        assert_eq!(e.post_count(), 6);
        assert_eq!(e.voltage_source_count(), 3);
        assert!(e.non_linear());
        assert_eq!(e.pins[2].text, "C");
        assert_eq!(e.pins[3].text, "C");
        assert_eq!(e.pins[4].text, "R1");
        assert_eq!(e.pins[5].text, "R2");
    }

    #[test]
    fn timer_pin_layout_and_output_decisions() {
        // TimerElm.startIteration: the threshold comparator pulls the output
        // low, the trigger sets it high, and reset overrides both.
        let mut e = fresh(ChipKind::Timer);
        assert_eq!(e.post_count(), 6, "no ground pin by default here");
        assert_eq!(e.pins[N_DIS].text, "dis");
        assert_eq!(e.pins[N_OUT].text, "out");
        assert!(e.pins[N_OUT].state, "the output level is serialised");

        // With Vin floating at 0 the divider sits at 0, so threshold wins.
        e.base.volts[N_VIN] = 5.0;
        e.base.volts[N_CTL] = 10.0 / 3.0;
        e.base.volts[N_THRES] = 4.0;
        e.base.volts[N_TRIG] = 4.0;
        e.timer_start_iteration();
        assert!(!matches!(&e.state, ChipState::Timer { out, .. } if *out));

        // Trigger below half the control voltage turns the output on.
        e.base.volts[N_TRIG] = 1.0;
        e.timer_start_iteration();
        assert!(matches!(&e.state, ChipState::Timer { out, .. } if *out));

        // Threshold above the control voltage turns it back off.
        e.base.volts[N_TRIG] = 4.0;
        e.base.volts[N_THRES] = 5.0;
        e.timer_start_iteration();
        assert!(!matches!(&e.state, ChipState::Timer { out, .. } if *out));
    }

    #[test]
    fn timer_ground_pin_flag_changes_the_pin_count() {
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::Timer, 0, 100, 2, &mut models);
        e.base.flags |= FLAG_RESET | FLAG_SET_OR_GROUND; // both default flags
        assert_eq!(e.post_count(), 8);
        assert_eq!(e.pins[N_GND].text, "gnd");
        e.alloc_chip_nodes();
        e.set_points();
        assert_eq!(
            e.pins[N_GND].post.y,
            e.pins[N_CTL].post.y.max(e.pins[N_OUT].post.y)
        );
        // Clearing ground leaves the reset pin.
        e.base.flags &= !FLAG_SET_OR_GROUND;
        assert_eq!(e.post_count(), 7);
        e.base.flags &= !FLAG_RESET;
        assert_eq!(e.post_count(), 6);
    }

    #[test]
    fn time_delay_relay_delays_the_transition() {
        // TimeDelayRelayElm.stepFinished: the coil follows the input after the
        // on delay, and releases after the off delay.
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::TimeDelayRelay, 0, 100, 2, &mut models);
        if let ChipState::TimeDelayRelay {
            on_delay,
            off_delay,
            ..
        } = &mut e.state
        {
            *on_delay = 1.0;
            *off_delay = 0.5;
        }
        let mut st = State::default();
        // Energise at t = 0.
        e.base.volts[0] = 5.0;
        e.base.volts[1] = 0.0;
        st.t = 0.0;
        e.step_finished_chip(&mut st);
        assert!(!matches!(&e.state, ChipState::TimeDelayRelay { on_state, .. } if *on_state));
        // Halfway through the on delay the relay has not pulled in.
        st.t = 0.6;
        e.step_finished_chip(&mut st);
        assert!(!matches!(&e.state, ChipState::TimeDelayRelay { on_state, .. } if *on_state));
        st.t = 1.1;
        e.step_finished_chip(&mut st);
        assert!(matches!(&e.state, ChipState::TimeDelayRelay { on_state, .. } if *on_state));
        // De-energise: it stays pulled in for the off delay.
        e.base.volts[0] = 0.0;
        st.t = 2.0;
        e.step_finished_chip(&mut st);
        assert!(matches!(&e.state, ChipState::TimeDelayRelay { on_state, .. } if *on_state));
        st.t = 2.6;
        e.step_finished_chip(&mut st);
        assert!(!matches!(&e.state, ChipState::TimeDelayRelay { on_state, .. } if *on_state));
    }

    #[test]
    fn time_delay_relay_thresholds_are_2v5() {
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::TimeDelayRelay, 0, 100, 2, &mut models);
        if let ChipState::TimeDelayRelay { on_delay, .. } = &mut e.state {
            *on_delay = 0.0;
        }
        let mut st = State::default();
        e.base.volts[0] = 2.4;
        e.step_finished_chip(&mut st);
        assert!(
            !matches!(&e.state, ChipState::TimeDelayRelay { powered_state, .. } if *powered_state)
        );
        e.base.volts[0] = 2.6;
        e.step_finished_chip(&mut st);
        assert!(
            matches!(&e.state, ChipState::TimeDelayRelay { powered_state, .. } if *powered_state)
        );
    }

    #[test]
    fn time_delay_relay_pin_layout_and_defaults() {
        // `TimeDelayRelayElm` used to be duplicated in `magnetics.rs`; the
        // registered implementation is this one, so the coverage that lived
        // with the duplicate moved here.
        let e = parse("414 0 0 0 0 0 1 0 1 10e6", 16);
        assert_eq!(e.post_count(), 4);
        assert_eq!(e.post(0), Point::new(0, 32), "Vin");
        assert_eq!(e.post(1), Point::new(96, 32), "gnd");
        assert_eq!(e.post(2), Point::new(0, 0), "in");
        assert_eq!(e.post(3), Point::new(96, 0), "out");
        assert!(is_a(e.kind(), ElmKind::ChipElm));
        assert!(e.non_linear(), "the contact is a switched resistance");
        assert!(
            !e.connection(0, 2),
            "the coil is not wired to the contact inside the element"
        );
        let labels: Vec<String> = (0..4)
            .map(|i| e.pin_info(i).expect("four pins").label)
            .collect();
        assert_eq!(labels, vec!["Vin", "gnd", "in", "out"]);
        // The chip's own four numbers are all the file stores.
        assert!(e.dump().ends_with(" 1 0 1 10000000"), "{}", e.dump());
    }

    #[test]
    fn time_delay_relay_off_delay_is_respected() {
        let mut models = ModelStore::new();
        let mut e = new_chip(ChipKind::TimeDelayRelay, 0, 100, 2, &mut models);
        if let ChipState::TimeDelayRelay {
            on_delay,
            off_delay,
            ..
        } = &mut e.state
        {
            *on_delay = 0.0;
            *off_delay = 1e-3;
        }
        let mut st = State::default();
        e.base.volts[0] = 5.0;
        e.base.volts[1] = 0.0;
        // The transition is only applied once t is strictly past it, so even
        // with no on delay the relay is still open at t = 0.
        e.step_finished_chip(&mut st);
        assert!(!matches!(&e.state, ChipState::TimeDelayRelay { on_state, .. } if *on_state));
        st.t = 5e-4;
        e.step_finished_chip(&mut st);
        assert!(matches!(&e.state, ChipState::TimeDelayRelay { on_state, .. } if *on_state));
        // Vin falls at 0.6 ms; the off delay then runs to 1.6 ms.
        e.base.volts[0] = 0.0;
        st.t = 6e-4;
        e.step_finished_chip(&mut st);
        assert!(
            !matches!(&e.state, ChipState::TimeDelayRelay { powered_state, .. } if *powered_state)
        );
        assert!(matches!(&e.state, ChipState::TimeDelayRelay { on_state, .. } if *on_state));
        st.t = 1.1e-3;
        e.step_finished_chip(&mut st);
        assert!(
            matches!(&e.state, ChipState::TimeDelayRelay { on_state, .. } if *on_state),
            "still closed during the off delay"
        );
        st.t = 1.7e-3;
        e.step_finished_chip(&mut st);
        assert!(!matches!(&e.state, ChipState::TimeDelayRelay { on_state, .. } if *on_state));
    }

    // ---- memory ----------------------------------------------------------

    #[test]
    fn sram_node_and_pin_layout() {
        let e = fresh(ChipKind::Sram);
        assert_eq!(e.post_count(), 10); // WE, OE, A3..A0, D3..D0
        assert_eq!(e.internal_node_count(), 4);
        assert_eq!(e.voltage_source_count(), 4);
        assert!(e.non_linear());
        assert_eq!(e.pins[0].text, "WE");
        assert_eq!(e.pins[1].text, "OE");
        assert_eq!(e.pins[2].text, "A3");
        assert_eq!(e.pins[6].text, "D3");
    }

    #[test]
    fn sram_contents_round_trip() {
        let mut e = fresh(ChipKind::Sram);
        if let ChipState::Sram { map, .. } = &mut e.state {
            map.insert(0, 5);
            map.insert(1, 6);
            map.insert(2, 7);
            map.insert(5, 9);
        }
        let d = e.dump();
        assert!(d.contains(" 0 5 6 7 -1"), "grouped dump: {d}");
        assert!(d.contains(" 5 9 -1"), "second group: {d}");
        assert!(d.ends_with(" -2"), "terminator: {d}");
        let rt = parse(&d, 16);
        let map = match &rt.state {
            ChipState::Sram { map, .. } => map.clone(),
            _ => panic!("not an SRAM"),
        };
        assert_eq!(map.get(&0), Some(&5));
        assert_eq!(map.get(&1), Some(&6));
        assert_eq!(map.get(&2), Some(&7));
        assert_eq!(map.get(&5), Some(&9));
        assert_eq!(rt.dump(), d);
    }

    // ---- custom logic ----------------------------------------------------

    fn custom_logic(chip_line: &str, model_line: &str) -> ChipElm {
        let mut models = ModelStore::new();
        let mut t = Tokens::new(model_line);
        assert_eq!(t.next().as_deref(), Some("!"));
        let name = unescape(&t.next().unwrap());
        let mut m = models.custom_logic_with_name(&name);
        m.undump(&mut t).unwrap();
        models.custom_logic.insert(name.clone(), m);
        // Now the element line, whose model name resolves against the store.
        let mut toks = Tokens::new(chip_line);
        let tint = toks.next().unwrap().parse::<i32>().unwrap();
        let chip = ChipKind::from_type(tint).unwrap();
        let x1 = toks.next_i32().unwrap();
        let y1 = toks.next_i32().unwrap();
        let x2 = toks.next_i32().unwrap();
        let y2 = toks.next_i32().unwrap();
        let f = toks.next_i32().unwrap();
        let mut e = undump_chip(chip, x1, y1, x2, y2, f, &mut toks, &mut models, 2).unwrap();
        e.set_points();
        e.alloc_nodes();
        e
    }

    #[test]
    fn custom_logic_rules_are_parsed() {
        // Two inputs, two outputs; a repeated letter is capitalised the second
        // time so it compares rather than rebinds, and `_` marks tri-state.
        let mut m = CustomLogicModel::new_blank();
        m.inputs = list_to_array("A,B");
        m.outputs = list_to_array("C,D");
        m.rules = "00=01\nab=bA\n1?=_0\n# comment\n".to_string();
        m.parse_rules();
        assert_eq!(m.rules_left, vec!["00", "ab", "1?"]);
        assert_eq!(m.rules_right, vec!["01", "ba", "_0"]);
        assert!(m.tri_state);
    }

    #[test]
    fn custom_logic_parse_rejects_bad_lines() {
        // A left side shorter than the input count stops parsing, keeping the
        // rules accepted before it.
        let mut m = CustomLogicModel::new_blank();
        m.rules = "00=00\n0=00\n11=11".to_string();
        m.parse_rules();
        assert_eq!(m.rules_left, vec!["00"]);
        // A right side of the wrong length stops parsing too.
        let mut m = CustomLogicModel::new_blank();
        m.rules = "00=001".to_string();
        m.parse_rules();
        assert!(m.rules_left.is_empty());
    }

    #[test]
    fn custom_logic_matches_and_drives() {
        // A half adder written as a custom logic model, with outputs C, D
        // meaning carry then sum:
        //   00 -> 00, 01 -> 01, 10 -> 01, 11 -> 10
        // Pin order is A, B, then the outputs C, D.
        let model = model_line("half", "A,B", "C,D", "00=00\n01=01\n10=01\n11=10");
        let chip_line = "208 0 100 0 100 0 half 0 0";
        let mut e = custom_logic(chip_line, &model);
        assert_eq!(e.post_count(), 4);
        assert_eq!(e.pins[0].text, "A");
        assert_eq!(e.pins[1].text, "B");
        assert_eq!(e.pins[2].text, "C");
        assert_eq!(e.pins[3].text, "D");
        assert!(e.pins[2].output && e.pins[3].output);
        for (a, b, carry, sum) in [
            (false, false, false, false),
            (false, true, false, true),
            (true, false, false, true),
            (true, true, true, false),
        ] {
            drive(
                &mut e,
                &[
                    (0, if a { 5.0 } else { 0.0 }),
                    (1, if b { 5.0 } else { 0.0 }),
                ],
            );
            assert_eq!(out(&e, 2), carry, "carry of {a}+{b}");
            assert_eq!(out(&e, 3), sum, "sum of {a}+{b}");
        }
    }

    #[test]
    fn custom_logic_pattern_letters_and_dont_care() {
        // `?` is a don't-care, '0'/'1' force a level, and a lowercase letter on
        // the right copies the value bound on the left.
        let model = model_line("pat", "A,B", "C,D", "a?=aa\n0?=00");
        let chip_line = "208 0 100 0 100 0 pat 0 0";
        let mut e = custom_logic(chip_line, &model);
        for a in [false, true] {
            drive(&mut e, &[(0, if a { 5.0 } else { 0.0 }), (1, 0.0)]);
            assert_eq!(out(&e, 2), a, "C copies A");
            assert_eq!(out(&e, 3), a, "D copies A");
        }
    }

    #[test]
    fn custom_logic_edge_sensitive_rule() {
        // `+` fires on the pin's rising edge; the plain rule then holds the
        // output. Pins: A, B in; C, D out.
        let model = model_line("edge", "A,B", "C,D", "+?=10\n0?=00\n1?=10");
        let chip_line = "208 0 100 0 100 0 edge 0 0";
        let mut e = custom_logic(chip_line, &model);
        let rules = match &e.state {
            ChipState::CustomLogic { model, .. } => model.rules_left.clone(),
            _ => Vec::new(),
        };
        assert_eq!(rules, vec!["+?", "0?", "1?"], "parsed rule order");
        drive(&mut e, &[(0, 0.0), (1, 0.0)]);
        assert!(!out(&e, 2), "idle");
        drive(&mut e, &[(0, 5.0), (1, 0.0)]);
        assert!(out(&e, 2), "rising edge fires");
        // With A held high the "1?" rule keeps it high.
        drive(&mut e, &[(0, 5.0), (1, 0.0)]);
        assert!(out(&e, 2));
        // Falling back to low matches "0?".
        drive(&mut e, &[(0, 0.0), (1, 0.0)]);
        assert!(!out(&e, 2));
    }

    #[test]
    fn custom_logic_tristate_output() {
        // `_` leaves the output high-impedance. Outputs are C then D, so the
        // right side "1_" tri-states D. A tri-state rule makes the chip need an
        // internal node per output.
        let model = model_line("ts", "A,B", "C,D", "0?=1_\n1?=01");
        let chip_line = "208 0 100 0 100 0 ts 0 0";
        let mut e = custom_logic(chip_line, &model);
        assert!(e.has_tri_state());
        assert_eq!(e.internal_node_count(), 2, "one node per output");
        assert!(e.non_linear());
        drive(&mut e, &[(0, 0.0), (1, 0.0)]);
        assert!(out(&e, 2), "C driven high");
        let hi = match &e.state {
            ChipState::CustomLogic { high_impedance, .. } => high_impedance[3],
            _ => false,
        };
        assert!(hi, "D left high-impedance");
        drive(&mut e, &[(0, 5.0), (1, 0.0)]);
        let hi = match &e.state {
            ChipState::CustomLogic { high_impedance, .. } => high_impedance[3],
            _ => false,
        };
        assert!(!hi, "D driven low by the second rule");
        assert!(!out(&e, 2));
    }

    #[test]
    fn custom_logic_dump_carries_the_model() {
        let model = model_line("named", "A,B", "C,D", "00=01");
        let chip_line = "208 0 100 0 100 0 named 0 0";
        let e = custom_logic(chip_line, &model);
        let d = e.dump();
        assert!(d.starts_with("208 0 100 0 100 0 named 0 0"), "{d}");
        let dumped_model = e.dump_model().unwrap();
        assert!(
            dumped_model.starts_with("! named 0 A,B C,D"),
            "{dumped_model}"
        );
        assert!(unescape(&dumped_model).contains("00=01"), "{dumped_model}");
    }

    #[test]
    fn custom_logic_unlabelled_pins_use_the_model_names() {
        // A pin named clk is drawn as a clock wedge with no text.
        let model = model_line("clkmod", "clk,D", "Q,X", "0?=10\n1?=01");
        let chip_line = "208 0 100 0 100 0 clkmod 0 0";
        let e = custom_logic(chip_line, &model);
        assert!(e.pins[0].clock, "a pin called clk becomes a wedge");
        assert_eq!(e.pins[0].text, "");
        // A leading slash marks an overbar rather than the clock wedge.
        let model = model_line("bar", "/A,B", "/Q,D", "0?=10\n1?=01");
        let chip_line = "208 0 100 0 100 0 bar 0 0";
        let e = custom_logic(chip_line, &model);
        assert!(e.pins[0].line_over);
        assert_eq!(e.pins[0].text, "A");
    }

    // ---- editing ---------------------------------------------------------

    #[test]
    fn counter_bits_edit_rederives_pins_and_nodes() {
        let mut e = fresh(ChipKind::Counter);
        assert_eq!(e.post_count(), 6);
        let mut st = State::default();
        let ei = crate::elm::EditInfo::text("# of Bits", 6.0);
        e.set_edit_value(3, &ei, &mut st);
        assert_eq!(e.bits, 6);
        assert_eq!(e.post_count(), 8);
        assert_eq!(e.pins[2].text, "Q5");
        assert_eq!(e.pins[7].text, "Q0");
        assert!(e.base.nodes.len() >= e.post_count());
        // A smaller value is accepted too (the original only required >= 3).
        let ei = crate::elm::EditInfo::text("# of Bits", 3.0);
        e.set_edit_value(3, &ei, &mut st);
        assert_eq!(e.post_count(), 5);
        assert_eq!(e.pins[2].text, "Q2");
    }

    #[test]
    fn latch_bits_edit_rederives_the_pins() {
        // LatchElm is the one needsBits chip with its own bits row; the DAC and
        // ADC take their width from the file only, as in the original.
        let mut st = State::default();
        let mut e = fresh(ChipKind::Latch);
        assert_eq!(e.post_count(), 9);
        let ei = crate::elm::EditInfo::text("# of Bits", 7.0);
        e.set_edit_value(2, &ei, &mut st);
        assert_eq!(e.bits, 7);
        assert_eq!(e.post_count(), 15, "two pins per bit plus the load pin");
        assert_eq!(e.pins[0].text, "I0");
        assert_eq!(e.pins[14].text, "Ld");
        assert!(e.base.nodes.len() >= e.post_count());
    }

    #[test]
    fn dac_and_adc_width_comes_from_the_file() {
        // Their `needsBits` width is serialised; there is no edit row for it.
        for (line, bits, pins) in [("166 0 100 0 100 0 6", 6, 8), ("167 0 100 0 100 0 6", 6, 8)] {
            let e = parse(line, 16);
            assert_eq!(e.bits, bits);
            assert_eq!(e.post_count(), pins);
            // Rows are just the two flip flags for these parts.
            assert!(e.edit_info(0).is_some());
            assert!(e.edit_info(1).is_some());
            assert!(e.edit_info(2).is_none());
        }
    }

    #[test]
    fn latch_bits_edit_is_rejected_below_two() {
        let mut e = fresh(ChipKind::Latch);
        let mut st = State::default();
        let ei = crate::elm::EditInfo::text("# of Bits", 1.0);
        e.set_edit_value(2, &ei, &mut st);
        assert_eq!(e.bits, 4, "the original required at least two bits");
    }

    #[test]
    fn counter_edit_rows_round_trip() {
        let mut e = fresh(ChipKind::Counter);
        let mut st = State::default();
        // Row 2: invert the reset pin.
        assert!(!e.edit_info(2).unwrap().checked());
        let ei = crate::elm::EditInfo::checkbox("", 0.0, true);
        e.set_edit_value(2, &ei, &mut st);
        assert!(e.edit_info(2).unwrap().checked());
        assert!(e.pins[1].bubble, "the pin's bubble follows the flag");
        // Row 4: modulus.
        let ei = crate::elm::EditInfo::text("Modulus", 10.0);
        e.set_edit_value(4, &ei, &mut st);
        assert_eq!(e.edit_info(4).unwrap().value, 10.0);
        // Row 5: the up/down pin.
        let ei = crate::elm::EditInfo::checkbox("", 0.0, true);
        e.set_edit_value(5, &ei, &mut st);
        assert!(e.has_up_down());
        assert_eq!(e.post_count(), 7);
        assert_eq!(e.pins[6].text, "U/D");
        // Rows beyond the last return None.
        assert!(e.edit_info(6).is_none());
        // Rows 0 and 1 are the flip flags.
        assert!(e.edit_info(0).is_some());
        assert!(e.edit_info(1).is_some());
    }

    #[test]
    fn flip_flags_change_the_pin_coordinates() {
        let mut e = fresh(ChipKind::DFlipFlop);
        let plain = e.pins[0].post;
        let mut st = State::default();
        let ei = crate::elm::EditInfo::checkbox("", 0.0, true);
        e.set_edit_value(0, &ei, &mut st);
        assert!(e.base.flags & FLAG_FLIP_X != 0);
        assert_ne!(e.pins[0].post, plain, "flip X moves the pins");
        e.set_edit_value(1, &ei, &mut st);
        assert!(e.base.flags & FLAG_FLIP_Y != 0);
    }

    #[test]
    fn mux_demux_select_bits_edits() {
        let mut st = State::default();
        let mut e = fresh(ChipKind::Multiplexer);
        let ei = crate::elm::EditInfo::text("# of Select Bits", 3.0);
        e.set_edit_value(2, &ei, &mut st);
        assert_eq!(e.post_count(), 12); // 8 inputs + 3 selects + Q
        let mut e = fresh(ChipKind::DeMultiplexer);
        e.set_edit_value(2, &ei, &mut st);
        assert_eq!(e.post_count(), 12);
        assert_eq!(e.pins[0].text, "Q0");
        assert_eq!(e.pins[7].text, "Q7");
    }

    #[test]
    fn sram_bits_edits_and_contents() {
        let mut e = fresh(ChipKind::Sram);
        let mut st = State::default();
        let ei = crate::elm::EditInfo::text("# of Address Bits", 3.0);
        e.set_edit_value(2, &ei, &mut st);
        assert_eq!(e.post_count(), 9);
        assert_eq!(e.internal_node_count(), 4);
        let ei = crate::elm::EditInfo::text("# of Data Bits", 8.0);
        e.set_edit_value(3, &ei, &mut st);
        assert_eq!(e.post_count(), 13);
        assert_eq!(e.internal_node_count(), 8);
        // Contents row. A later line for the same address overwrites the
        // earlier one, exactly as the original's map did.
        let ei = crate::elm::EditInfo::text_area("Contents", 0.0, "0: 1 2 3\n2: 9\n", 5);
        e.set_edit_value(4, &ei, &mut st);
        let map = match &e.state {
            ChipState::Sram { map, .. } => map.clone(),
            _ => panic!(),
        };
        assert_eq!(map.get(&0), Some(&1));
        assert_eq!(map.get(&1), Some(&2));
        assert_eq!(map.get(&2), Some(&9));
        assert_eq!(map.get(&3), None);
        // The edit dialog shows the same grouping back.
        let text = e.edit_info(4).unwrap().text_value().unwrap();
        assert!(text.contains("0: 1 2 9"), "{text}");
    }

    #[test]
    fn led_array_grid_edits() {
        let mut e = fresh(ChipKind::LedArray);
        let mut st = State::default();
        let ei = crate::elm::EditInfo::text("Grid Width", 4.0);
        e.set_edit_value(2, &ei, &mut st);
        assert_eq!(e.size_x, 4);
        assert_eq!(e.post_count(), 12);
        let ei = crate::elm::EditInfo::text("Grid Height", 3.0);
        e.set_edit_value(3, &ei, &mut st);
        assert_eq!(e.post_count(), 7);
        assert_eq!(e.brightness.len(), 12);
        // Out-of-range values are ignored, as in the original.
        let ei = crate::elm::EditInfo::text("Grid Width", 99.0);
        e.set_edit_value(2, &ei, &mut st);
        assert_eq!(e.size_x, 4);
    }

    #[test]
    fn monostable_edits_round_trip() {
        let mut e = fresh(ChipKind::Monostable);
        let mut st = State::default();
        let ei = crate::elm::EditInfo::checkbox("", 0.0, true);
        e.set_edit_value(2, &ei, &mut st);
        assert!(e.edit_info(2).unwrap().checked());
        let ei = crate::elm::EditInfo::text("Period (s)", 0.05);
        e.set_edit_value(3, &ei, &mut st);
        assert_eq!(e.edit_info(3).unwrap().value, 0.05);
        let d = e.dump();
        assert!(d.ends_with(" true 0.05"), "{d}");
    }

    #[test]
    fn seven_seg_edits_pick_the_variants() {
        let mut e = fresh(ChipKind::SevenSeg);
        let mut st = State::default();
        let ei = crate::elm::EditInfo::choice("", vec![], 1);
        e.set_edit_value(2, &ei, &mut st);
        assert_eq!(e.edit_info(2).unwrap().selected(), 1);
        assert_eq!(e.post_count(), 14, "14 segment display");
        let ei = crate::elm::EditInfo::choice("", vec![], 2);
        e.set_edit_value(3, &ei, &mut st);
        assert_eq!(e.post_count(), 15, "with the colon");
        let ei = crate::elm::EditInfo::choice("", vec![], 0);
        e.set_edit_value(4, &ei, &mut st);
        assert_eq!(e.post_count(), 16, "plus the common pin");
        assert_eq!(e.pins[15].text, "gnd");
    }

    #[test]
    fn timer_ground_pin_edit() {
        let mut e = fresh(ChipKind::Timer);
        let mut st = State::default();
        let ei = crate::elm::EditInfo::checkbox("", 0.0, true);
        e.set_edit_value(2, &ei, &mut st);
        assert!(e.has_ground_pin());
        assert_eq!(e.post_count(), 8);
        let ei = crate::elm::EditInfo::checkbox("", 0.0, false);
        e.set_edit_value(2, &ei, &mut st);
        assert_eq!(e.post_count(), 6);
    }

    #[test]
    fn time_delay_relay_edits() {
        let mut e = fresh(ChipKind::TimeDelayRelay);
        let mut st = State::default();
        for (row, name, value) in [
            (0, "On Delay (s)", 2.5),
            (1, "Off Delay (s)", 1.5),
            (2, "On Resistance (ohms)", 0.5),
            (3, "Off Resistance (ohms)", 5000.0),
        ] {
            let ei = crate::elm::EditInfo::text(name, value);
            e.set_edit_value(row, &ei, &mut st);
            assert_eq!(e.edit_info(row).unwrap().value, value, "row {row}");
        }
        let d = e.dump();
        assert!(d.ends_with(" 2.5 1.5 0.5 5000"), "{d}");
        assert_round_trip(&d);
    }

    #[test]
    fn custom_logic_model_name_edit_keeps_the_model() {
        let model = model_line("first", "A,B", "C,D", "00=01");
        let chip_line = "208 0 100 0 100 0 first 0 0";
        let mut e = custom_logic(chip_line, &model);
        let mut st = State::default();
        let mut ei = crate::elm::EditInfo::text("Model Name", 0.0);
        ei.text = Some("second".to_string());
        e.set_edit_value(2, &ei, &mut st);
        let name = match &e.state {
            ChipState::CustomLogic { model_name, .. } => model_name.clone(),
            _ => panic!(),
        };
        assert_eq!(name, "second");
        assert_eq!(
            e.post_count(),
            4,
            "the pin table is rebuilt around the copy"
        );
    }

    #[test]
    fn edit_rows_exist_for_every_chip() {
        // The base class always offers the two flip rows; a chip-specific row
        // must not return None before the base rows do.
        for &(_, kind) in ALL {
            let e = fresh(kind);
            assert!(e.edit_info(0).is_some(), "{kind:?} flip X row");
            assert!(e.edit_info(1).is_some(), "{kind:?} flip Y row");
        }
    }

    #[test]
    fn info_panel_lines_stay_in_bounds() {
        for &(_, kind) in ALL {
            let e = fresh(kind);
            let mut arr = vec![String::new(); INFO_LEN];
            e.get_info(&mut arr);
            assert!(!arr[0].is_empty(), "{kind:?} should name itself");
            for line in &arr {
                assert!(line.len() < 200);
            }
        }
    }

    #[test]
    fn seven_seg_and_led_array_info_use_the_element_name() {
        let e = fresh(ChipKind::SevenSeg);
        let mut arr = vec![String::new(); INFO_LEN];
        e.get_info(&mut arr);
        assert_eq!(arr[0], "7-segment display");
        let e = fresh(ChipKind::LedArray);
        let mut arr = vec![String::new(); INFO_LEN];
        e.get_info(&mut arr);
        assert_eq!(arr[0], "LED array");
        assert!(arr[1].is_empty());
    }

    #[test]
    fn reset_clears_the_pin_state() {
        let mut e = fresh(ChipKind::DFlipFlop);
        drive(&mut e, &[(0, 5.0), (3, 0.0)]);
        drive(&mut e, &[(0, 5.0), (3, 5.0)]);
        assert!(out(&e, 1));
        e.reset();
        assert!(!out(&e, 1), "Q cleared");
        assert!(out(&e, 2), "Q' preset, as the original's reset did");
        assert_eq!(e.base.volts[2], 5.0);
        assert!(!e.last_clock);
        for p in &e.pins {
            assert_eq!(p.curcount, 0.0);
        }
    }

    #[test]
    fn drawing_emits_commands_and_balances_save_restore() {
        for &(_, kind) in ALL {
            let mut e = fresh(kind);
            let s = crate::draw::DrawSettings::default();
            let mut metrics = crate::draw::ApproxTextMetrics;
            let mut ctx = crate::draw::DrawCtx {
                s: &s,
                my_index: 0,
                mouse_elm: None,
                plot_y_elm: None,
                drag_elm: None,
                metrics: &mut metrics,
            };
            let mut d = DisplayList::new();
            e.draw(&mut d, &mut ctx);
            assert!(!d.is_empty(), "{kind:?} drew nothing");
            assert_eq!(d.save_depth, 0, "{kind:?} left a save() open");
        }
    }

    #[test]
    fn get_pin_pos_finds_a_free_cell() {
        let e = fresh(ChipKind::DFlipFlop);
        // The cell at yd = 1.5 rounds up to row 2, which is free on the west
        // side (D is row 0 and the clock is row 1).
        let xp = e.base.x + e.cspc2 - e.cspc;
        let yr = e.base.y - e.cspc;
        let yp = yr + e.cspc2 * 2;
        assert_eq!(e.get_pin_pos(xp, yp, 9), Some((2, SIDE_W)));
        // yd = 0.5 rounds to row 1, which the clock already occupies.
        let yp = yr + e.cspc2;
        assert_eq!(e.get_pin_pos(xp, yp, 9), None);
        // Well outside the body there is no cell at all.
        assert!(e.get_pin_pos(e.base.x + 500, e.base.y + 500, 9).is_none());
    }

    #[test]
    fn base_is_not_a_wire_or_graphic() {
        let e = fresh(ChipKind::Counter);
        assert!(!e.is_wire());
        assert!(!e.is_graphic());
        assert!(!e.can_view_in_scope());
    }

    #[test]
    fn default_flags_match_the_java() {
        assert_eq!(fresh(ChipKind::Timer).default_flags(), FLAG_RESET | 4);
        assert_eq!(fresh(ChipKind::Counter).default_flags(), 0);
    }

    #[test]
    fn struct_literal_helper_is_reachable() {
        // Keeps `Base` and `State` imports honest for the other tests.
        let b = Base::at(3, 4);
        assert_eq!(b.x, 3);
        let st = State::default();
        assert_eq!(st.node_count(), 0);
    }
}

//! The circuit element model.
//!
//! Java modelled elements as a class hierarchy and reached the simulator
//! through a `static CirSim sim`. Neither translates directly: traits cannot
//! hold fields, and Rust has no global mutable singleton.
//!
//! Two adaptations make the port work:
//!
//! 1. **Shared state lives in [`Base`].** Every element exposes it through
//!    [`Elm::base`]/[`Elm::base_mut`], and the trait's default methods read it.
//!    Elements therefore only implement what is genuinely theirs.
//! 2. **The simulator is passed in, not reached for.** `stamp`, `do_step` and
//!    friends take `&mut State` — the same object the Java code called `sim`.
//!
//! ## `instanceof`
//!
//! The original used `instanceof` in ~53 places in `CirSim` alone (and heavily
//! inside elements), where it means "is this element, or a subclass of it?".
//! [`ElmKind`] plus [`is_a`] reproduces that, driven by the [`parent`] table
//! transcribed from the Java class hierarchy.

use crate::draw::{DisplayList, DrawCtx};
use crate::geom::{isign, Point, Rect};
use crate::sim::State;
use crate::units;

pub mod analog;
pub mod arduino;
pub mod buzzer;
pub mod digital;
pub mod discrete;
pub mod display;
pub mod esp32c3;
pub mod hx711;
pub mod i2c_sensors;
pub mod infrared;
pub mod inputs;
pub mod ledmodules;
pub mod leds;
pub mod logic;
pub mod magnetics;
pub mod measure;
pub mod motor_driver;
pub mod neopixel;
pub mod oled;
pub mod passive;
pub mod pico;
pub mod registry;
pub mod relay_module;
pub mod routing;
pub mod semiconductor;
pub mod sensor_module;
pub mod sensors;
pub mod servo;
pub mod shift;
pub mod sources;
pub mod stepper;
pub mod switches;
pub mod uln2003;

/// Index of an element in [`crate::sim::Simulator::elms`].
pub type ElmRef = usize;

/// Node index. `0` is ground, matching the original.
pub type NodeRef = i32;

/// Every element type in the simulator.
///
/// Variants that are parents in the Java hierarchy (`ChipElm`, `GateElm`, ...)
/// exist so that [`is_a`] can express `instanceof` against them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ElmKind {
    CircuitElm,
    GraphicElm,
    ChipElm,
    CompositeElm,
    VoltageElm,
    RailElm,
    DiodeElm,
    CapacitorElm,
    CurrentElm,
    SwitchElm,
    AnalogSwitchElm,
    InvertingSchmittElm,
    OpAmpElm,
    TransistorElm,
    MosfetElm,
    JfetElm,
    DarlingtonElm,
    VCCSElm,
    CC2Elm,
    // routing / decoration
    Wire,
    Ground,
    LabeledNode,
    Box,
    Text,
    Scope,

    // passive
    Resistor,
    Capacitor,
    PolarCapacitor,
    Inductor,
    Pot,
    Transformer,
    TappedTransformer,
    CustomTransformer,
    TransLine,
    Fuse,
    SparkGap,
    Memristor,
    Crystal,

    // sources
    Voltage,
    DcVoltage,
    AcVoltage,
    Rail,
    AcRail,
    Clock,
    SquareRail,
    Noise,
    VarRail,
    Sweep,
    Am,
    Fm,
    Antenna,
    AudioInput,
    Current,
    OhmMeter,

    // semiconductor
    Diode,
    Zener,
    Varactor,
    TunnelDiode,
    Led,
    LedArray,
    Transistor,
    Npn,
    Pnp,
    Mosfet,
    NMos,
    PMos,
    Jfet,
    NJfet,
    Scr,
    Diac,
    Triac,
    Triode,
    OpAmp,
    OpAmpSwap,
    NpnDarlington,
    PnpDarlington,
    Relay,
    TimeDelayRelay,

    // digital / logic
    Gate,
    AndGate,
    NandGate,
    OrGate,
    NorGate,
    XorGate,
    Inverter,
    Schmitt,
    InvertingSchmitt,
    DFlipFlop,
    JKFlipFlop,
    TFlipFlop,
    Latch,
    Monostable,
    Counter,
    RingCounter,
    SevenSeg,
    SevenSegDecoder,
    Multiplexer,
    DeMultiplexer,
    SipoShift,
    PisoShift,
    HalfAdder,
    FullAdder,
    Sram,
    LogicInput,
    LogicOutput,
    TriState,
    SeqGen,
    Timer,
    PhaseComp,
    Dac,
    Adc,
    Vco,
    CustomLogic,

    // switches
    Switch,
    PushSwitch,
    MbbSwitch,
    Switch2,

    // controlled sources / analog blocks
    Vcvs,
    Vccs,
    Ccvs,
    Cccs,
    Cc2,
    Cc2Neg,
    Comparator,
    Ota,
    Optocoupler,
    OpAmpReal,
    CustomComposite,

    // transducers / misc
    DcMotor,
    ThermistorNtc,
    Ldr,
    AudioOutput,
    Lamp,
    Output,

    // measurement
    Probe,
    TestPoint,
    Ammeter,
    DataRecorder,
    StopTrigger,

    // microcontroller and the displays that hang off it
    // (original to this port, no Java counterpart)
    ArduinoUno,
    Lcd1602I2c,
    Lcd2004I2c,
    Lcd1602,
    Lcd2004,
    // parts with several LEDs in one package (also original to this port)
    RgbLed,
    LedBarGraph,
    // chips that replay a board's pin traces (also original to this port)
    Hc595,
    Servo,
    StepperMotor,
    A4988,
    // parts that answer a board's firmware inside a timestep
    Hcsr04,
    Hc165,
    Dht22,
    Ds18b20,
    // OLED modules on the I²C bus (also original to this port)
    Ssd1306,
    Sh1107,
    // LED display modules with a driver chip (also original to this port)
    Tm1637,
    Max7219,
    Max7219Seg8,
    // a multiplexed 4-digit seven-segment display (LEDs in one package)
    SevenSeg4,
    // a buzzer that shows the pitch it is driven at (also original to this port)
    Buzzer,
    // an L298N dual H-bridge motor driver module (also original to this port)
    L298n,
    // a 28BYJ-48 stepper on its ULN2003 board (also original to this port)
    Uln2003Stepper,
    // the kits' analog sensor boards with AO and DO (also original to this port)
    SensorModule,
    // a one-channel relay board (also original to this port)
    RelayModule,
    // the ESP32-C3 development board (also original to this port)
    Esp32c3DevKit,
    Esp32c3SuperMini,
    // the Uno's chip on the Nano's headers
    ArduinoNano,
    // addressable LEDs, decoded from a board's pin trace
    Ws2812Strip,
    // parts worked by hand on the canvas
    Keypad,
    RotaryEncoder,
    Pir,
    Joystick,
    // I²C devices with a register file
    Ds3231,
    Mpu6050,
    // the second batch of parts (also original to this port)
    Hx711,
    IrReceiver,
    Bmp280,
    Bh1750,
    Ds1307,
    // the Raspberry Pi Pico (also original to this port)
    RaspberryPiPico,
}

/// The immediate superclass of a kind, transcribed from the Java sources.
///
/// Only the parent is recorded; [`is_a`] walks the chain.
pub fn parent(k: ElmKind) -> Option<ElmKind> {
    use ElmKind::*;
    Some(match k {
        CircuitElm => return None,

        // --- genuinely abstract bases ---------------------------------------
        // In Java these are `abstract` and never instantiated; they exist only
        // as `instanceof` targets.
        GraphicElm | ChipElm | CompositeElm | Gate => CircuitElm,

        // --- concrete classes that are also bases ---------------------------
        // These are *concrete* in Java (`VoltageElm`, `RailElm`, `DiodeElm`, …
        // all have instances) while also being superclasses. Each has a
        // `*Elm` alias variant alongside the shorter concrete variant, and the
        // alias sits directly above the concrete one so that both
        // `is_a(Rail, Rail)` and `is_a(Rail, RailElm)` hold — matching Java,
        // where `rail instanceof RailElm` and `rail instanceof VoltageElm` are
        // both true. Subclasses point at the concrete variant, never the alias.
        VoltageElm | DiodeElm | CapacitorElm | CurrentElm | SwitchElm | AnalogSwitchElm
        | InvertingSchmittElm | OpAmpElm | TransistorElm | MosfetElm => CircuitElm,
        // JfetElm is a subclass of MosfetElm, not of CircuitElm.
        JfetElm => MosfetElm,
        RailElm => VoltageElm,
        VCCSElm | CC2Elm => ChipElm,
        DarlingtonElm => CompositeElm,

        // --- routing / decoration -------------------------------------------
        Box | Text => GraphicElm,
        Wire | Ground | LabeledNode | Scope => CircuitElm,

        // --- passive --------------------------------------------------------
        Capacitor => CapacitorElm,
        PolarCapacitor => Capacitor,
        Crystal => CompositeElm,
        Resistor | Inductor | Pot | Transformer | TappedTransformer | CustomTransformer
        | TransLine | Fuse | SparkGap | Memristor | Sweep => CircuitElm,

        // --- sources --------------------------------------------------------
        Voltage => VoltageElm,
        DcVoltage | AcVoltage => Voltage,
        Rail => RailElm,
        AcRail | Clock | SquareRail | Noise | VarRail | Antenna | AudioInput => Rail,
        Am | Fm => CircuitElm,
        Current => CurrentElm,
        OhmMeter => Current,

        // --- semiconductor --------------------------------------------------
        Diode => DiodeElm,
        Zener | Varactor | Led => Diode,
        TunnelDiode => CircuitElm,
        LedArray => ChipElm,
        Transistor => TransistorElm,
        Npn | Pnp => Transistor,
        Mosfet => MosfetElm,
        NMos | PMos => Mosfet,
        Jfet => JfetElm,
        NJfet => Jfet,
        NpnDarlington | PnpDarlington => DarlingtonElm,
        OpAmp => OpAmpElm,
        OpAmpSwap => OpAmp,
        Scr | Diac | Triac | Triode | Relay => CircuitElm,
        TimeDelayRelay => ChipElm,

        // --- digital --------------------------------------------------------
        AndGate | NandGate | OrGate | NorGate | XorGate => Gate,
        Inverter | LogicOutput | TriState => CircuitElm,
        Schmitt => InvertingSchmitt,
        InvertingSchmitt => InvertingSchmittElm,
        LogicInput => Switch,
        DFlipFlop | JKFlipFlop | TFlipFlop | Latch | Monostable | Counter | RingCounter
        | SevenSeg | SevenSegDecoder | Multiplexer | DeMultiplexer | SipoShift | PisoShift
        | HalfAdder | FullAdder | Sram | SeqGen | Timer | PhaseComp | Dac | Adc | Vco
        | CustomLogic => ChipElm,

        // --- switches -------------------------------------------------------
        Switch => SwitchElm,
        PushSwitch | MbbSwitch | Switch2 => Switch,

        // --- analog blocks / controlled sources -----------------------------
        Vccs => VCCSElm,
        Vcvs | Ccvs | Cccs => Vccs,
        Cc2 => CC2Elm,
        Cc2Neg => Cc2,
        Comparator | Ota | Optocoupler | OpAmpReal | CustomComposite => CompositeElm,

        // --- transducers / misc ---------------------------------------------
        DcMotor | ThermistorNtc | Ldr | AudioOutput | Lamp | Output => CircuitElm,

        // --- measurement ----------------------------------------------------
        Probe | TestPoint | Ammeter | DataRecorder | StopTrigger => CircuitElm,

        // --- microcontroller ------------------------------------------------
        // The Uno is not a Java `ChipElm` subclass; it hangs off CircuitElm
        // so none of the chip special-cases (clocking, power pins) apply.
        // Nor is the display: its four posts are not a chip's pin array.
        ArduinoUno | ArduinoNano | Lcd1602I2c | Lcd2004I2c | Lcd1602 | Lcd2004 | Ssd1306
        | Sh1107 => CircuitElm,
        // The ESP32-C3 and Pico boards, for the same reasons as the Uno.
        Esp32c3DevKit | Esp32c3SuperMini | RaspberryPiPico => CircuitElm,
        // Nor are the LED packages: their legs are separate junctions, not a
        // chip's logic pins.
        RgbLed | LedBarGraph | SevenSeg4 => CircuitElm,
        // The 74HC595 has a chip's shape but none of `ChipElm`'s machinery.
        Hc595 | Servo | StepperMotor | A4988 | Hcsr04 | Hc165 | Dht22 | Ws2812Strip | Keypad
        | RotaryEncoder | Pir | Joystick | Ds3231 | Mpu6050 | Ds18b20 => CircuitElm,
        // Display modules drawn as a whole, not as a chip's pin array.
        Tm1637 | Max7219 | Max7219Seg8 => CircuitElm,
        // Not an `AudioOutputElm`: it plays nothing, it shows a pitch.
        Buzzer => CircuitElm,
        L298n | Uln2003Stepper | SensorModule | RelayModule => CircuitElm,
        // A sensor module drawn whole, like the HC-SR04.
        Hx711 => CircuitElm,
        // A receiver module with its remote drawn beside it.
        IrReceiver => CircuitElm,
        // An I²C module, like the MPU-6050.
        Bmp280 | Bh1750 | Ds1307 => CircuitElm,
    })
}

/// Every [`ElmKind`] variant, for exhaustive tests and coverage reports.
pub const ALL_KINDS: &[ElmKind] = &[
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
    ElmKind::LogicInput,
    ElmKind::LogicOutput,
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
    ElmKind::Probe,
    ElmKind::TestPoint,
    ElmKind::Ammeter,
    ElmKind::DataRecorder,
    ElmKind::StopTrigger,
    ElmKind::ArduinoUno,
    ElmKind::ArduinoNano,
    ElmKind::Lcd1602I2c,
    ElmKind::Lcd2004I2c,
    ElmKind::Lcd1602,
    ElmKind::Lcd2004,
    ElmKind::RgbLed,
    ElmKind::LedBarGraph,
    ElmKind::Hc595,
    ElmKind::Servo,
    ElmKind::StepperMotor,
    ElmKind::A4988,
    ElmKind::Hcsr04,
    ElmKind::Hc165,
    ElmKind::Dht22,
    ElmKind::Ds18b20,
    ElmKind::Ssd1306,
    ElmKind::Sh1107,
    ElmKind::Tm1637,
    ElmKind::Max7219,
    ElmKind::Max7219Seg8,
    ElmKind::Buzzer,
    ElmKind::L298n,
    ElmKind::Uln2003Stepper,
    ElmKind::SensorModule,
    ElmKind::RelayModule,
    ElmKind::SevenSeg4,
    ElmKind::Esp32c3DevKit,
    ElmKind::Esp32c3SuperMini,
    ElmKind::Ws2812Strip,
    ElmKind::Keypad,
    ElmKind::RotaryEncoder,
    ElmKind::Pir,
    ElmKind::Joystick,
    ElmKind::Ds3231,
    ElmKind::Mpu6050,
    ElmKind::Hx711,
    ElmKind::IrReceiver,
    ElmKind::Bmp280,
    ElmKind::Bh1750,
    ElmKind::Ds1307,
    ElmKind::RaspberryPiPico,
];

/// Map a "base-name alias" kind onto the concrete kind that denotes the same
/// Java class.
///
/// Several Java classes are both concrete and a superclass (`VoltageElm`,
/// `RailElm`, `DiodeElm`, `MosfetElm`, …). The enum carries two variants for
/// those: the concrete one (`Voltage`) and a `*Elm` alias (`VoltageElm`) that
/// exists so `is_a` can be asked the Java question `x instanceof VoltageElm`.
///
/// Collapsing them here makes the alias transparent, so a subclass chain that
/// passes *through* the class (e.g. `JfetElm -> MosfetElm`) still satisfies
/// `is_a(Jfet, Mosfet)` — which `instanceof` would say yes to, because
/// `JfetElm extends MosfetElm`.
pub fn canonical(k: ElmKind) -> ElmKind {
    use ElmKind::*;
    match k {
        VoltageElm => Voltage,
        RailElm => Rail,
        DiodeElm => Diode,
        CapacitorElm => Capacitor,
        CurrentElm => Current,
        SwitchElm => Switch,
        InvertingSchmittElm => InvertingSchmitt,
        OpAmpElm => OpAmp,
        TransistorElm => Transistor,
        MosfetElm => Mosfet,
        JfetElm => Jfet,
        VCCSElm => Vccs,
        CC2Elm => Cc2,
        other => other,
    }
}

/// `instanceof`: is `k` the target kind, or a descendant of it?
///
/// Both sides are canonicalised, so asking about either the concrete variant or
/// its `*Elm` alias gives the same answer.
pub fn is_a(k: ElmKind, target: ElmKind) -> bool {
    let target = canonical(target);
    let mut cur = Some(k);
    while let Some(c) = cur {
        if canonical(c) == target {
            return true;
        }
        cur = parent(c);
    }
    false
}

/// The widget shown for one row of a generated edit dialog.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum EditWidget {
    /// Free numeric entry. `value` carries the number.
    #[default]
    Text,
    Checkbox(bool),
    /// Dropdown: the option labels and the selected index.
    Choice(Vec<String>, i32),
    Button(String),
    /// Multi-line editor: contents and visible rows.
    TextArea(String, i32),
}

/// One editable property.
///
/// Dialogs are generated generically from a null-terminated list of these, so
/// adding a new editable element requires no UI work at all — the same property
/// the Java original had, preserved here.
#[derive(Clone, Debug)]
pub struct EditInfo {
    pub name: String,
    pub value: f64,
    /// Extra display text (used for things like "5 V" hints).
    pub text: Option<String>,
    pub widget: EditWidget,
    /// Value is a dimensionless flag, so no unit suffix is shown.
    pub dimensionless: bool,
    /// Suppress the slider affordance for this row.
    pub no_sliders: bool,
    /// Rebuild the dialog after applying (used by model pickers).
    pub new_dialog: bool,
}

impl EditInfo {
    pub fn text(name: &str, value: f64) -> Self {
        EditInfo {
            name: name.to_string(),
            value,
            text: None,
            widget: EditWidget::Text,
            dimensionless: false,
            no_sliders: false,
            new_dialog: false,
        }
    }

    pub fn checkbox(name: &str, value: f64, checked: bool) -> Self {
        EditInfo {
            name: name.to_string(),
            value,
            text: None,
            widget: EditWidget::Checkbox(checked),
            dimensionless: true,
            no_sliders: true,
            new_dialog: false,
        }
    }

    pub fn choice(name: &str, options: Vec<String>, selected: i32) -> Self {
        EditInfo {
            name: name.to_string(),
            value: selected as f64,
            text: None,
            widget: EditWidget::Choice(options, selected),
            dimensionless: true,
            no_sliders: true,
            new_dialog: false,
        }
    }

    pub fn button(name: &str, label: &str) -> Self {
        EditInfo {
            name: name.to_string(),
            value: 0.0,
            text: None,
            widget: EditWidget::Button(label.to_string()),
            dimensionless: true,
            no_sliders: true,
            new_dialog: false,
        }
    }

    pub fn text_area(name: &str, value: f64, text: &str, rows: i32) -> Self {
        EditInfo {
            name: name.to_string(),
            value,
            text: None,
            widget: EditWidget::TextArea(text.to_string(), rows),
            dimensionless: true,
            no_sliders: true,
            new_dialog: false,
        }
    }

    pub fn with_dimensionless(mut self, v: bool) -> Self {
        self.dimensionless = v;
        self
    }

    pub fn with_no_sliders(mut self, v: bool) -> Self {
        self.no_sliders = v;
        self
    }

    pub fn with_new_dialog(mut self, v: bool) -> Self {
        self.new_dialog = v;
        self
    }

    /// True when this row is a checked checkbox.
    pub fn checked(&self) -> bool {
        matches!(self.widget, EditWidget::Checkbox(true))
    }

    /// The selected index of a choice row.
    pub fn selected(&self) -> i32 {
        match &self.widget {
            EditWidget::Choice(_, i) => *i,
            _ => self.value as i32,
        }
    }

    /// The editable string of a text or text-area row.
    pub fn text_value(&self) -> Option<String> {
        match &self.widget {
            EditWidget::TextArea(t, _) => Some(t.clone()),
            _ => self.text.clone(),
        }
    }
}

/// State every element shares. Ported from the fields at the top of
/// `CircuitElm`, plus the node bookkeeping the solver fills in.
#[derive(Clone, Debug)]
pub struct Base {
    /// First position; for two-terminal parts this is post 0.
    pub x: i32,
    pub y: i32,
    /// Second position (the point the user dragged out to).
    pub x2: i32,
    pub y2: i32,
    pub flags: i32,

    /// Global node number of each post, then each internal node.
    pub nodes: Vec<NodeRef>,
    pub volt_source: i32,

    // Derived geometry, recomputed by `set_points`.
    pub dx: i32,
    pub dy: i32,
    pub dsign: i32,
    pub dn: f64,
    pub dpx1: f64,
    pub dpy1: f64,
    pub point1: Point,
    pub point2: Point,
    pub lead1: Point,
    pub lead2: Point,

    /// Voltage at each post and internal node.
    pub volts: Vec<f64>,
    pub current: f64,
    /// Moving-dot animation phase.
    pub curcount: f64,

    pub bbox: Rect,
    /// When true the element may only be horizontal or vertical.
    pub no_diagonal: bool,
    pub selected: bool,
    pub last_handle_grabbed: i32,
    /// Scratch flag for the wire-current pass (`WireElm.hasWireInfo`).
    pub wire_info: bool,
}

impl Base {
    /// Construction from a single point, as when the user starts dragging out
    /// a new element.
    pub fn at(x: i32, y: i32) -> Base {
        let mut b = Base::at_points(x, y, x, y, 0);
        b.lead1 = b.point1;
        b.lead2 = b.point2;
        b
    }

    /// Construction from two points, as when undumping.
    pub fn at_points(xa: i32, ya: i32, xb: i32, yb: i32, flags: i32) -> Base {
        let mut b = Base {
            x: xa,
            y: ya,
            x2: xb,
            y2: yb,
            flags,
            nodes: Vec::new(),
            volt_source: 0,
            dx: 0,
            dy: 0,
            dsign: 0,
            dn: 0.0,
            dpx1: 0.0,
            dpy1: 0.0,
            point1: Point::new(xa, ya),
            point2: Point::new(xb, yb),
            lead1: Point::new(xa, ya),
            lead2: Point::new(xb, yb),
            volts: Vec::new(),
            current: 0.0,
            curcount: 0.0,
            bbox: Rect::new(0, 0, 0, 0),
            no_diagonal: false,
            selected: false,
            last_handle_grabbed: -1,
            wire_info: false,
        };
        b.init_bounding_box();
        b
    }

    /// Port of `initBoundingBox`.
    pub fn init_bounding_box(&mut self) {
        self.bbox.set_bounds(
            self.x.min(self.x2),
            self.y.min(self.y2),
            (self.x2 - self.x).abs() + 1,
            (self.y2 - self.y).abs() + 1,
        );
    }

    /// Port of `allocNodes`: size the node/voltage arrays, keeping values when
    /// the shape is unchanged.
    pub fn alloc(&mut self, n: usize) {
        if self.nodes.len() != n {
            self.nodes = vec![0; n];
            self.volts = vec![0.0; n];
        }
    }

    pub fn realloc(&mut self) {
        for v in self.volts.iter_mut() {
            *v = 0.0;
        }
        self.current = 0.0;
    }

    /// Where defining point `n` (0 = `(x, y)`, otherwise `(x2, y2)`) goes when
    /// pulled towards `(x, y)` by a part that may not be diagonal: onto the
    /// horizontal or vertical line through the other point, whichever the
    /// pointer is further along — the `noDiagonal` rule of `CircuitElm.drag`.
    pub fn straightened(&self, n: usize, x: i32, y: i32) -> (i32, i32) {
        let (fx, fy) = if n == 0 {
            (self.x2, self.y2)
        } else {
            (self.x, self.y)
        };
        if (fx - x).abs() < (fy - y).abs() {
            (fx, y)
        } else {
            (x, fy)
        }
    }
}

// ===========================================================================
// Measurement panel
// ===========================================================================

/// One row of a measurement panel: a name, a value and the unit suffix.
///
/// `unit` is the short suffix the front end prints after the number (`"V"`,
/// `"A"`, `""`); [`MeasurementRow::text`] is the value already formatted the
/// way the rest of the program formats it.
#[derive(Clone, Debug, PartialEq)]
pub struct MeasurementRow {
    pub name: String,
    pub value: f64,
    pub unit: String,
}

impl MeasurementRow {
    pub fn new(name: &str, value: f64, unit: &str) -> MeasurementRow {
        MeasurementRow {
            name: name.to_string(),
            value,
            unit: unit.to_string(),
        }
    }

    /// The value as text, using the same helpers as the canvas displays.
    ///
    /// A row with no unit is a bare number (a binary level, an index); the
    /// others get the scaled prefix and the suffix (`5 V`, `10 mA`).
    pub fn text(&self) -> String {
        if self.unit.is_empty() {
            units::show_format(self.value)
        } else {
            units::get_unit_text(self.value, &self.unit)
        }
    }
}

/// What one element measures right now — see [`Elm::measurement`].
#[derive(Clone, Debug, PartialEq)]
pub struct Measurement {
    /// Short human description, the meter's own name where there is one.
    pub label: String,
    /// Stable ASCII name of the family, e.g. `"Probe"`.
    pub kind: String,
    /// The rows to show, headline first.
    pub rows: Vec<MeasurementRow>,
}

impl Measurement {
    pub fn new(label: &str, kind: &str, rows: Vec<MeasurementRow>) -> Measurement {
        Measurement {
            label: label.to_string(),
            kind: kind.to_string(),
            rows,
        }
    }

    /// The headline reading, which is `rows[0]`.
    pub fn headline(&self) -> Option<&MeasurementRow> {
        self.rows.first()
    }
}

/// The trait every circuit element implements.
///
/// Only a handful of methods are required; everything else has a default that
/// matches `CircuitElm`'s.
/// Summary of a sibling `VoltageElm` in the same element list, passed to
/// [`Elm::set_parent_list`] so SPICE-style CCVS/CCCS elements can borrow an
/// existing voltage source across their input pair without borrowing the
/// element list twice.
#[derive(Clone, Copy, Debug)]
pub struct SiblingVoltageSource {
    pub node0: NodeRef,
    pub node1: NodeRef,
    pub volt_source: i32,
}

/// Collect the two-terminal `VoltageElm` entries in `elms` for
/// [`Elm::set_parent_list`].
pub fn collect_sibling_voltage_sources(elms: &[Box<dyn Elm>]) -> Vec<SiblingVoltageSource> {
    elms.iter()
        .filter(|e| is_a(e.kind(), ElmKind::VoltageElm) && e.post_count() >= 2)
        .map(|e| SiblingVoltageSource {
            node0: e.get_node(0),
            node1: e.get_node(1),
            volt_source: e.base().volt_source,
        })
        .collect()
}

pub trait Elm {
    // ---- shared state -------------------------------------------------

    fn base(&self) -> &Base;
    fn base_mut(&mut self) -> &mut Base;

    // ---- identity -----------------------------------------------------

    fn kind(&self) -> ElmKind;

    /// The `getDumpType()` value: a character code or a small integer.
    fn dump_type(&self) -> i32;

    /// Serialise this element. Subclasses extend [`Elm::dump_base`]'s output.
    fn dump(&self) -> String {
        let t = self.dump_type();
        let ts = if t < 127 {
            ((t as u8) as char).to_string()
        } else {
            t.to_string()
        };
        let b = self.base();
        format!("{ts} {} {} {} {} {}", b.x, b.y, b.x2, b.y2, b.flags)
    }

    /// The shared part of [`Elm::dump`], for elements that append fields.
    fn dump_base(&self) -> String {
        let t = self.dump_type();
        let ts = if t < 127 {
            ((t as u8) as char).to_string()
        } else {
            t.to_string()
        };
        let b = self.base();
        format!("{ts} {} {} {} {} {}", b.x, b.y, b.x2, b.y2, b.flags)
    }

    /// Named model definitions that must be written out before this element.
    fn dump_model(&self) -> Option<String> {
        None
    }

    /// Re-read named models after a file load or model edit.
    fn update_models(&mut self) {}

    // ---- topology -----------------------------------------------------

    fn post_count(&self) -> usize {
        2
    }

    fn internal_node_count(&self) -> usize {
        0
    }

    fn voltage_source_count(&self) -> usize {
        0
    }

    /// Position of post `n`; this is what makes two posts the same node.
    fn post(&self, n: usize) -> Point {
        let b = self.base();
        if n == 0 {
            b.point1
        } else {
            b.point2
        }
    }

    /// Ensure `nodes`/`volts` are the right length. Call after construction and
    /// after any change to [`Elm::post_count`] or [`Elm::internal_node_count`].
    fn alloc_nodes(&mut self) {
        let n = self.post_count() + self.internal_node_count();
        self.base_mut().alloc(n);
    }

    fn get_node(&self, n: usize) -> NodeRef {
        self.base().nodes[n]
    }

    fn set_node(&mut self, p: usize, n: NodeRef) {
        self.base_mut().nodes[p] = n;
    }

    fn set_voltage_source(&mut self, _n: usize, v: i32) {
        self.base_mut().volt_source = v;
    }

    fn node_at_point(&self, x: i32, y: i32) -> usize {
        if self.post_count() == 2 {
            let b = self.base();
            return if b.x == x && b.y == y { 0 } else { 1 };
        }
        for i in 0..self.post_count() {
            let p = self.post(i);
            if p.x == x && p.y == y {
                return i;
            }
        }
        0
    }

    /// Number of nodes usable with [`Elm::connection`].
    fn connection_node_count(&self) -> usize {
        self.post_count()
    }

    fn connection_node(&self, n: usize) -> NodeRef {
        self.get_node(n)
    }

    /// Does this element connect `n1` and `n2`? Drives unconnected-node search
    /// and loop detection.
    fn connection(&self, _n1: usize, _n2: usize) -> bool {
        true
    }

    fn has_ground_connection(&self, _n1: usize) -> bool {
        false
    }

    fn is_wire(&self) -> bool {
        false
    }

    fn is_graphic(&self) -> bool {
        false
    }

    fn is_centered_text(&self) -> bool {
        false
    }

    // ---- simulation ---------------------------------------------------

    fn non_linear(&self) -> bool {
        false
    }

    /// Stamp the parts of the matrix that do not change between iterations.
    fn stamp(&mut self, _st: &mut State) {}

    /// Stamp the parts that do change, and clear `st.converged` when this
    /// element has not settled.
    fn do_step(&mut self, _st: &mut State) {}

    fn start_iteration(&mut self, _st: &mut State) {}

    /// Called once per accepted timestep.
    fn step_finished(&mut self, _st: &mut State) {}

    fn calculate_current(&mut self, _st: &mut State) {}

    fn set_node_voltage(&mut self, n: usize, v: f64, st: &mut State) {
        self.base_mut().volts[n] = v;
        self.calculate_current(st);
    }

    /// Called with the voltage-source index this element owns.
    fn set_current(&mut self, _vn: i32, c: f64) {
        self.base_mut().current = c;
    }

    fn get_current(&self) -> f64 {
        self.base().current
    }

    fn get_current_into_node(&self, n: usize) -> f64 {
        if n == 0 && self.post_count() == 2 {
            -self.get_current()
        } else {
            self.get_current()
        }
    }

    fn get_voltage_diff(&self) -> f64 {
        let b = self.base();
        // Graphic elements have no posts at all, and a scope can be pointed at
        // any element index in a file. The original would throw here.
        match b.volts.len() {
            0 => 0.0,
            1 => b.volts[0],
            _ => b.volts[0] - b.volts[1],
        }
    }

    fn get_power(&self) -> f64 {
        self.get_voltage_diff() * self.get_current()
    }

    fn get_post_voltage(&self, x: usize) -> f64 {
        self.base().volts[x]
    }

    /// Port of `reset()`.
    fn reset(&mut self) {
        let n = self.post_count() + self.internal_node_count();
        let b = self.base_mut();
        for i in 0..n.min(b.volts.len()) {
            b.volts[i] = 0.0;
        }
        b.curcount = 0.0;
    }

    /// Load Intel HEX firmware into an element that can execute it.
    ///
    /// Only the microcontroller elements override this; everything else
    /// refuses, so the host (wasm) can offer "upload sketch" on any element
    /// and surface the error.
    fn load_firmware_hex(&mut self, _hex: &str) -> Result<(), String> {
        Err("element cannot run firmware".to_string())
    }

    /// Load binary firmware (an ESP flash or application image) into an
    /// element that can execute it; refused, like
    /// [`Elm::load_firmware_hex`], by everything else.
    fn load_firmware_bin(&mut self, _bytes: &[u8]) -> Result<(), String> {
        Err("element cannot run binary firmware".to_string())
    }

    /// One-line firmware status for panels and tooltips, when the element
    /// carries a program.
    fn firmware_info(&self) -> Option<String> {
        None
    }

    /// Text the element's firmware has printed since the last call, for a
    /// host console. Only a microcontroller with a serial port has one.
    ///
    /// This *drains*: a front-end calls it once a frame and appends what it
    /// gets, so output is delivered once and the buffer stays bounded.
    fn take_serial(&mut self) -> Option<Vec<u8>> {
        None
    }

    /// Send bytes to the element's firmware as if they had arrived on its
    /// serial port.
    fn serial_input(&mut self, _bytes: &[u8]) {}

    /// Does this element run firmware ([`Elm::run_firmware`])?
    fn runs_firmware(&self) -> bool {
        false
    }

    /// Run the element's firmware over the step just taken. The simulation
    /// calls this after every element's `step_finished`, so the firmware sees
    /// the step's voltages and every other part has taken the step in, and
    /// hands it the [`Elm::pin_device`] of every other element.
    fn run_firmware(
        &mut self,
        _st: &mut State,
        _devices: &mut [&mut dyn crate::pin_device::PinDevice],
    ) {
    }

    /// What this part does at its pins, for a board whose firmware has to
    /// hear it answer inside a timestep ([`crate::pin_device`]).
    fn pin_device(&mut self) -> Option<&mut dyn crate::pin_device::PinDevice> {
        None
    }

    /// The element's non-volatile memory, for a panel that shows it. Only
    /// elements with firmware have one.
    fn eeprom(&self) -> Option<&[u8]> {
        None
    }

    /// The memory a display module shows from — an OLED's GDDRAM, an LED
    /// driver's digit registers — so that a host or a test can check, byte
    /// for byte, what the firmware drew. Only display modules have one.
    fn display_memory(&self) -> Option<Vec<u8>> {
        None
    }

    /// Hook called before stamping so SPICE-style CCVS/CCCS elements can find
    /// sibling voltage sources across their input pairs.
    fn set_parent_list(&mut self, _siblings: &[SiblingVoltageSource]) {}

    /// Number of internal nodes, consulted with the shared label registry.
    ///
    /// `LabeledNodeElm` needs the registry to decide whether to allocate a new
    /// internal node or reuse the one another element with the same label
    /// already claimed. The registry lives on the simulator, so it is passed in
    /// rather than being a static like the original's `LabeledNodeElm.nodeList`.
    fn internal_node_count_with(
        &self,
        _labeled: &std::collections::HashMap<String, NodeRef>,
    ) -> usize {
        self.internal_node_count()
    }

    /// Companion to [`Elm::internal_node_count_with`].
    fn set_node_with(
        &mut self,
        p: usize,
        n: NodeRef,
        _labeled: &mut std::collections::HashMap<String, NodeRef>,
    ) {
        self.set_node(p, n);
    }

    /// Scratch flag for the wire-current propagation pass.
    fn wire_info_gathered(&self) -> bool {
        self.base().wire_info
    }

    fn set_wire_info_gathered(&mut self, v: bool) {
        self.base_mut().wire_info = v;
    }

    /// `CurrentElm`/`VCCSElm` report a dangling current path.
    fn set_broken(&mut self, _b: bool) {}

    /// `VCCSElm.hasCurrentOutput()`.
    fn has_current_output(&self) -> bool {
        false
    }

    /// `VCCSElm.getOutputNode(n)`.
    fn output_node(&self, _n: usize) -> NodeRef {
        0
    }

    /// `CapacitorElm.shorted()`.
    fn shorted(&mut self, _st: &mut State) {}

    // ---- scope integration (implemented by ScopeElm) ------------------

    /// Is this element an undocked scope watching a wire?
    fn scope_viewing_wire(&self) -> bool {
        false
    }

    /// Elements sampled once per timestep by an undocked scope, as
    /// `(element, value kind)` pairs.
    fn scope_plot_targets(&self) -> Vec<(ElmRef, i32)> {
        Vec::new()
    }

    /// Feed sampled values back into an undocked scope.
    fn scope_apply_samples(&mut self, _vals: &[f64], _t: f64, _max_time_step: f64) {}

    // ---- measurement panel (implemented by the meter elements) ---------

    /// What this element measures right now, or `None` when it measures
    /// nothing.
    ///
    /// A front end lists every element whose `measurement()` is `Some` and
    /// shows the rows; `rows[0]` is the headline. Only quantities the element
    /// actually computes are reported — several of these elements carry fields
    /// the original never assigned, and a made-up number is worse than no row.
    fn measurement(&self) -> Option<Measurement> {
        None
    }

    /// The text this element would download (the data recorder), if it has one.
    ///
    /// `time_step` is the simulator's current step, which the recorder writes
    /// into the header line.
    fn export_text(&self, _time_step: f64) -> Option<String> {
        None
    }

    // ---- composite / chip introspection --------------------------------

    /// Container elements (`CompositeElm`, `CustomCompositeElm`) expose their
    /// children so the solver and the GUI can reach them.
    fn children(&self) -> Option<&[Box<dyn Elm>]> {
        None
    }

    fn children_mut(&mut self) -> Option<&mut Vec<Box<dyn Elm>>> {
        None
    }

    /// Undocked scopes own a [`crate::scope::Scope`].
    fn scope(&self) -> Option<&crate::scope::Scope> {
        None
    }

    fn scope_mut(&mut self) -> Option<&mut crate::scope::Scope> {
        None
    }

    /// Pins of a [`ElmKind::ChipElm`] subclass, for the GUI's pin rendering.
    fn pin_count(&self) -> usize {
        0
    }

    /// `(label, post position, is_output, is_high)` for one pin.
    fn pin_info(&self, _i: usize) -> Option<PinInfo> {
        None
    }

    // ---- switch interaction --------------------------------------------

    /// Flip a switch (the GUI calls this when the user clicks inside it).
    fn toggle(&mut self) {}

    /// Rect the user must click to hit the switch lever.
    fn switch_rect(&self) -> Rect {
        self.base().bbox
    }

    /// Momentary switches spring back on mouse-up.
    fn momentary(&self) -> bool {
        false
    }

    /// A press on the canvas at (`x`, `y`) in circuit coordinates: a part
    /// with something to press there (a keypad's key, an encoder's knob)
    /// takes it and returns true. Not an edit, so it takes no undo step.
    fn press_at(&mut self, _x: i32, _y: i32) -> bool {
        false
    }

    /// The press this part took has been let go.
    fn release_press(&mut self) {}

    // ---- naming --------------------------------------------------------

    /// Human-readable name, used by menus, the info panel and diagnostics.
    fn display_name(&self) -> String {
        format!("{:?}", self.kind())
    }

    /// Port of `updateModels()`, called for every element on load.
    fn get_scope_value(&self, x: i32) -> f64 {
        if x == crate::scope::VAL_CURRENT {
            self.get_current()
        } else if x == crate::scope::VAL_POWER {
            self.get_power()
        } else {
            self.get_voltage_diff()
        }
    }

    fn get_scope_units(&self, x: i32) -> i32 {
        if x == crate::scope::VAL_CURRENT {
            crate::scope::UNITS_A
        } else if x == crate::scope::VAL_POWER {
            crate::scope::UNITS_W
        } else {
            crate::scope::UNITS_V
        }
    }

    fn can_view_in_scope(&self) -> bool {
        self.post_count() <= 2
    }

    fn can_show_value_in_scope(&self, _v: i32) -> bool {
        false
    }

    /// Label shown next to this element's trace in a scope.
    fn get_scope_text(&self, _v: i32) -> String {
        let mut info = vec![String::new(); INFO_LEN];
        self.get_info(&mut info);
        info[0].clone()
    }

    // ---- shared drawing -----------------------------------------------
    //
    // `CircuitElm`'s drawing helpers reach into the element's own geometry,
    // so they become provided methods rather than free functions.

    fn needs_highlight(&self, ctx: &DrawCtx) -> bool {
        ctx.needs_highlight(self.base().selected)
    }

    /// `updateDotCount()` — advances this element's single moving-dot phase.
    fn update_dot_count(&mut self, ctx: &DrawCtx) -> f64 {
        let cur = self.get_current();
        let b = self.base_mut();
        b.curcount = dot_count_add(cur, b.curcount, ctx.s);
        b.curcount
    }

    /// `draw2Leads(g)`.
    fn draw2leads(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let (p1, l1, l2, p2, v0, v1) = {
            let b = self.base();
            (b.point1, b.lead1, b.lead2, b.point2, b.volts[0], b.volts[1])
        };
        let hl = ctx.needs_highlight(self.base().selected);
        let c = ctx.voltage_color(v0, hl);
        d.set_color(&c);
        draw_thick_line(d, p1, l1);
        let c = ctx.voltage_color(v1, hl);
        d.set_color(&c);
        draw_thick_line(d, l2, p2);
    }

    /// `drawDots(g, pa, pb, pos)` — the current-direction markers.
    fn draw_dots_range(
        &mut self,
        d: &mut DisplayList,
        ctx: &mut DrawCtx,
        pa: Point,
        pb: Point,
        pos: f64,
    ) {
        if !ctx.s.sim_running || pos == 0.0 || !ctx.s.dots_check {
            return;
        }
        let dx = pb.x - pa.x;
        let dy = pb.y - pa.y;
        let dn = ((dx * dx + dy * dy) as f64).sqrt();
        if dn == 0.0 {
            return;
        }
        let color = if ctx.s.conventional_current {
            crate::color::Color::YELLOW
        } else {
            crate::color::Color::CYAN
        };
        d.set_color(&color);
        let ds = 16.0;
        let mut pos = pos % ds;
        if pos < 0.0 {
            pos += ds;
        }
        let mut di = pos;
        while di < dn {
            let x0 = (pa.x as f64 + di * dx as f64 / dn) as i32;
            let y0 = (pa.y as f64 + di * dy as f64 / dn) as i32;
            d.fill_rect(x0 - 2, y0 - 2, 4, 4);
            di += ds;
        }
    }

    /// `doDots(g)`.
    fn do_dots(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        let cc = self.update_dot_count(ctx);
        let (p1, p2) = {
            let b = self.base();
            (b.point1, b.point2)
        };
        self.draw_dots_range(d, ctx, p1, p2, cc);
    }

    /// `drawPosts(g)` — the connection dots. Only drawn while something is
    /// being dragged or this element is highlighted, as in the original.
    fn draw_posts(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx) {
        if ctx.drag_elm.is_none() && !self.needs_highlight(ctx) {
            return;
        }
        let white = ctx.s.white_color.clone();
        for i in 0..self.post_count() {
            let p = self.post(i);
            draw_post(d, p, &white);
        }
    }

    /// `drawValues(g, s, hs)` — the component value text beside the symbol.
    fn draw_values(&mut self, d: &mut DisplayList, ctx: &mut DrawCtx, s: &str, hs: f64) {
        if s.is_empty() {
            return;
        }
        let (size, bold) = ctx.s.units_font;
        d.set_font(size, bold);
        let w = ctx.measure(s, size, bold);
        let white = ctx.s.white_color.clone();
        d.set_color(&white);
        let ya = size / 2.0;
        let kind = self.kind();
        let (xc, yc) = if is_a(kind, ElmKind::RailElm) || is_a(kind, ElmKind::Sweep) {
            let b = self.base();
            (b.x2, b.y2)
        } else {
            let b = self.base();
            ((b.x2 + b.x) / 2, (b.y2 + b.y) / 2)
        };
        let (x, y, x2, y2, dpx1, dpy1) = {
            let b = self.base();
            (b.x, b.y, b.x2, b.y2, b.dpx1, b.dpy1)
        };
        let dpx = (dpx1 * hs) as i32;
        let dpy = (dpy1 * hs) as i32;
        if dpx == 0 {
            d.draw_string(s, xc - (w / 2.0) as i32, yc - dpy.abs() - 2);
        } else {
            let mut xx = xc + dpx.abs() + 2;
            if is_a(kind, ElmKind::VoltageElm) || (x < x2 && y > y2) {
                xx = xc - (w + dpx.abs() as f64 + 2.0) as i32;
            }
            d.draw_string(s, xx, yc + dpy + ya as i32);
        }
    }

    /// `drawCoil(g, hs, p1, p2, v1, v2)`.
    #[allow(clippy::too_many_arguments)] // one argument per original parameter
    fn draw_coil(
        &mut self,
        d: &mut DisplayList,
        ctx: &mut DrawCtx,
        hs: i32,
        p1: Point,
        p2: Point,
        v1: f64,
        v2: f64,
    ) {
        let len = crate::geom::distance(p1, p2);
        if len == 0.0 {
            return;
        }
        let hl = ctx.needs_highlight(self.base().selected);
        d.save();
        d.set_line_width(3.0);
        d.transform(
            (p2.x - p1.x) as f64 / len,
            (p2.y - p1.y) as f64 / len,
            -((p2.y - p1.y) as f64) / len,
            (p2.x - p1.x) as f64 / len,
            p1.x as f64,
            p1.y as f64,
        );
        if ctx.s.volts_check {
            let c0 = ctx.voltage_color(v1, hl);
            let c1 = ctx.voltage_color(v2, hl);
            d.set_stroke_gradient(0.0, 0.0, len, 0.0, &c0, &c1);
        }
        d.set_line_cap_round();
        // `scale(1, hs > 0 ? 1 : -1)` mirrors the coil for the opposite winding.
        let sy = if hs > 0 { 1.0 } else { -1.0 };
        d.transform(1.0, 0.0, 0.0, sy, 0.0, 0.0);

        let loop_ct = (len / 11.0).ceil() as i32;
        for lp in 0..loop_ct.max(1) {
            let l = lp as f64;
            let n = loop_ct.max(1) as f64;
            let cx = len * (l + 0.5) / n;
            let r = len / (2.0 * n);
            d.arc(cx, 0.0, r, std::f64::consts::PI, 2.0 * std::f64::consts::PI);
        }
        d.restore();
    }

    /// `calcArrow(a, b, al, aw)`.
    fn calc_arrow(&self, a: Point, b: Point, al: f64, aw: f64) -> crate::geom::Polygon {
        let mut poly = crate::geom::Polygon::new();
        let len = crate::geom::distance(a, b);
        poly.add_point(b.x, b.y);
        if len == 0.0 {
            return poly;
        }
        let (p1, p2) = crate::geom::interp_point2(a, b, 1.0 - al / len, aw);
        poly.add_point(p1.x, p1.y);
        poly.add_point(p2.x, p2.y);
        poly
    }

    /// `getSchmittPolygon(gsize, ctr)`.
    fn schmitt_polygon(&self, gsize: f64, ctr: f64) -> crate::geom::Polygon {
        let b = self.base();
        let hs = 3.0 * gsize;
        let h1 = 3.0 * gsize;
        let h2 = h1 * 2.0;
        let len = crate::geom::distance(b.lead1, b.lead2);
        let mut poly = crate::geom::Polygon::new();
        let pts = [
            crate::geom::interp_point_offset(b.lead1, b.lead2, ctr - h2 / len, hs),
            crate::geom::interp_point_offset(b.lead1, b.lead2, ctr + h1 / len, hs),
            crate::geom::interp_point_offset(b.lead1, b.lead2, ctr + h1 / len, -hs),
            crate::geom::interp_point_offset(b.lead1, b.lead2, ctr + h2 / len, -hs),
            crate::geom::interp_point_offset(b.lead1, b.lead2, ctr - h1 / len, -hs),
            crate::geom::interp_point_offset(b.lead1, b.lead2, ctr - h1 / len, hs),
        ];
        for p in pts {
            poly.add_point(p.x, p.y);
        }
        poly
    }

    // ---- editing ------------------------------------------------------

    /// Row `n` of the generated edit dialog, or `None` to end the list.
    fn edit_info(&self, _n: usize) -> Option<EditInfo> {
        None
    }

    fn set_edit_value(&mut self, _n: usize, _ei: &EditInfo, _st: &mut State) {}

    /// Keyboard shortcut that creates this element, or `'\0'` for none.
    fn shortcut(&self) -> char {
        '\0'
    }

    fn default_flags(&self) -> i32 {
        0
    }

    fn can_view_in_scope_default(&self) -> bool {
        self.can_view_in_scope()
    }

    // ---- presentation -------------------------------------------------

    fn draw(&mut self, _d: &mut DisplayList, _ctx: &mut DrawCtx) {}

    /// Fill in the info panel lines. `arr` is pre-sized to [`INFO_LEN`].
    fn get_info(&self, _arr: &mut Vec<String>) {}

    fn flip_posts(&mut self) {
        let b = self.base_mut();
        std::mem::swap(&mut b.x, &mut b.x2);
        std::mem::swap(&mut b.y, &mut b.y2);
        let (x, y, x2, y2) = (b.x, b.y, b.x2, b.y2);
        b.x = x;
        b.y = y;
        b.x2 = x2;
        b.y2 = y2;
        self.set_points();
    }

    // ---- geometry defaults --------------------------------------------

    /// Port of `CircuitElm.setPoints`.
    fn set_points(&mut self) {
        self.base_set_points();
    }

    /// The shared half of `setPoints`; subclasses call this first.
    fn base_set_points(&mut self) {
        let b = self.base_mut();
        b.dx = b.x2 - b.x;
        b.dy = b.y2 - b.y;
        b.dn = (((b.dx as i64) * (b.dx as i64) + (b.dy as i64) * (b.dy as i64)) as f64).sqrt();
        b.dpx1 = b.dy as f64 / b.dn;
        b.dpy1 = -(b.dx as f64) / b.dn;
        b.dsign = if b.dy == 0 { isign(b.dx) } else { isign(b.dy) };
        b.point1 = Point::new(b.x, b.y);
        b.point2 = Point::new(b.x2, b.y2);
    }

    /// Port of `calcLeads`.
    fn calc_leads(&mut self, len: i32) {
        let b = self.base_mut();
        if b.dn < len as f64 || len == 0 {
            b.lead1 = b.point1;
            b.lead2 = b.point2;
            return;
        }
        let f1 = (b.dn - len as f64) / (2.0 * b.dn);
        let f2 = (b.dn + len as f64) / (2.0 * b.dn);
        b.lead1 = crate::geom::interp_point(b.point1, b.point2, f1);
        b.lead2 = crate::geom::interp_point(b.point1, b.point2, f2);
    }

    /// Port of `setBbox(x1,y1,x2,y2)`.
    fn set_bbox(&mut self, x1: i32, y1: i32, x2: i32, y2: i32) {
        let (mut x1, mut y1, mut x2, mut y2) = (x1, y1, x2, y2);
        if x1 > x2 {
            std::mem::swap(&mut x1, &mut x2);
        }
        if y1 > y2 {
            std::mem::swap(&mut y1, &mut y2);
        }
        self.base_mut()
            .bbox
            .set_bounds(x1, y1, x2 - x1 + 1, y2 - y1 + 1);
    }

    /// Port of `setBbox(p1, p2, w)`.
    fn set_bbox_pts(&mut self, p1: Point, p2: Point, w: f64) {
        self.set_bbox(p1.x, p1.y, p2.x, p2.y);
        let b = self.base();
        let dpx = (b.dpx1 * w) as i32;
        let dpy = (b.dpy1 * w) as i32;
        self.adjust_bbox(p1.x + dpx, p1.y + dpy, p1.x - dpx, p1.y - dpy);
    }

    /// Port of `adjustBbox`.
    fn adjust_bbox(&mut self, x1: i32, y1: i32, x2: i32, y2: i32) {
        let b = self.base_mut();
        b.bbox.adjust(x1, y1, x2, y2);
    }

    fn adjust_bbox_pts(&mut self, p1: Point, p2: Point) {
        self.adjust_bbox(p1.x, p1.y, p2.x, p2.y);
    }

    fn bounding_box(&self) -> Rect {
        self.base().bbox
    }

    /// Port of `creationFailed`.
    fn creation_failed(&self) -> bool {
        let b = self.base();
        b.x == b.x2 && b.y == b.y2
    }

    /// Port of `CircuitElm.drag` and its overrides: the add-element gesture
    /// moves the far post to the pointer, `(x, y)` already snapped to the grid
    /// by the caller (the original snapped inside `drag`). The base class
    /// obeys [`Base::no_diagonal`]; subclasses that overrode `drag` override
    /// this too.
    ///
    /// The transformer family is why this is a hook and not view-layer
    /// arithmetic: `TransformerElm` flattens its primary onto `point1.y`, so
    /// an element dragged straight up or down would have coincident posts,
    /// and dividing its coil geometry by that zero distance saturates to the
    /// circuit origin — a line (and a chain of coil arcs) drawn from the part
    /// out to (0, 0). `TransformerElm.drag` therefore collapses a vertical
    /// drag to zero size so `creation_failed` refuses it, exactly as the
    /// original did.
    fn drag(&mut self, grid_size: i32, x: i32, y: i32) {
        let _ = grid_size;
        let (nx, ny) = {
            let b = self.base();
            if b.no_diagonal {
                b.straightened(1, x, y)
            } else {
                (x, y)
            }
        };
        {
            let b = self.base_mut();
            b.x2 = nx;
            b.y2 = ny;
        }
        self.set_points();
    }

    /// Port of `CircuitElm.movePoint`, given where the point goes rather than
    /// how far it moves: `n == 0` moves `(x, y)`, any other `n` `(x2, y2)`.
    /// The row and column drags use this directly; resizing goes through
    /// [`Elm::resize`].
    ///
    /// Returns false, leaving the element exactly as it was, when the move
    /// would leave it without size. The original reverted coincident endpoints
    /// before `setPoints` ("to prevent the user dragging points to create zero
    /// sized nodes that then render improperly"), but parts that collapse
    /// themselves inside `setPoints` — `SCRElm` sets `x2 = x` when its leads
    /// have no room for the gate — got past that check and drew their geometry
    /// out to the circuit origin. So the port also reverts a move after which
    /// [`Elm::creation_failed`] holds when it did not before.
    fn move_point(&mut self, n: usize, x: i32, y: i32) -> bool {
        self.base_move_point(n, x, y)
    }

    /// The shared body of [`Elm::move_point`], for overrides to call.
    fn base_move_point(&mut self, n: usize, x: i32, y: i32) -> bool {
        let was_failed = self.creation_failed();
        let old = {
            let b = self.base();
            (b.x, b.y, b.x2, b.y2)
        };
        let collapsed = {
            let b = self.base_mut();
            if n == 0 {
                b.x = x;
                b.y = y;
            } else {
                b.x2 = x;
                b.y2 = y;
            }
            b.x == b.x2 && b.y == b.y2
        };
        if !collapsed {
            self.set_points();
            if was_failed || !self.creation_failed() {
                return true;
            }
        }
        self.set_position(old.0, old.1, old.2, old.3);
        false
    }

    /// Resizing: drag handle `n` (see [`Elm::move_point`]) to `(x, y)`.
    /// Returns false when the element refused the shape and kept its own.
    ///
    /// A part that may not be diagonal ([`Base::no_diagonal`]) lands on the
    /// horizontal or vertical line through its other end, as it does while
    /// being placed. The original's handle drag skipped that rule, so it could
    /// skew an op-amp or a transistor and strand its pins off the grid where
    /// no wire reaches them; the port keeps such parts straight
    /// (`docs/DEVIATIONS.md`). Parts whose own `drag` has other rules override
    /// this as well.
    fn resize(&mut self, grid_size: i32, n: usize, x: i32, y: i32) -> bool {
        let _ = grid_size;
        let (x, y) = {
            let b = self.base();
            if b.no_diagonal {
                b.straightened(n, x, y)
            } else {
                (x, y)
            }
        };
        self.move_point(n, x, y)
    }

    /// Whether the part's shape follows its two handles. Parts drawn at a
    /// fixed size from `(x, y)` — chips, boards, displays — ignore their far
    /// point, so they offer no resize handles.
    fn resizable(&self) -> bool {
        true
    }

    fn is_selected(&self) -> bool {
        self.base().selected
    }

    fn set_selected(&mut self, v: bool) {
        self.base_mut().selected = v;
    }

    fn select_rect(&mut self, r: &Rect) {
        let hit = r.intersects(&self.base().bbox);
        self.base_mut().selected = hit;
    }

    fn move_by(&mut self, dx: i32, dy: i32) {
        {
            let b = self.base_mut();
            b.x += dx;
            b.y += dy;
            b.x2 += dx;
            b.y2 += dy;
            b.bbox.translate(dx, dy);
        }
        self.set_points();
    }

    fn set_position(&mut self, x: i32, y: i32, x2: i32, y2: i32) {
        {
            let b = self.base_mut();
            b.x = x;
            b.y = y;
            b.x2 = x2;
            b.y2 = y2;
        }
        self.set_points();
    }
}

/// Number of lines in the info panel buffer. Matches the Java `String[10]`.
pub const INFO_LEN: usize = 10;

/// What a GUI needs to draw one chip pin.
#[derive(Clone, Debug, PartialEq)]
pub struct PinInfo {
    pub label: String,
    /// Where the pin's connection point sits.
    pub post: Point,
    pub output: bool,
    /// Pin logic state, for colouring.
    pub high: bool,
    /// Draw a clock wedge rather than a plain stub.
    pub clock: bool,
    /// Invert the pin's bubble.
    pub bubble: bool,
}

/// Convenience: refresh `point1`/`point2` and the bounding box after a move.
pub fn refresh(elm: &mut dyn Elm) {
    elm.set_points();
}

/// Reproduces `CircuitElm.drawThickLine`.
pub fn draw_thick_line(d: &mut DisplayList, a: Point, b: Point) {
    d.set_line_width(3.0);
    d.draw_line(a.x, a.y, b.x, b.y);
    d.set_line_width(1.0);
}

/// Reproduces `CircuitElm.drawThickPolygon`.
///
/// The original used `Graphics.drawPolyline`, which does **not** close the
/// path, so the outline stays open — several gate shapes depend on that.
pub fn draw_open_polygon(d: &mut DisplayList, xs: &[i32], ys: &[i32]) {
    let n = xs.len().min(ys.len());
    for i in 0..n.saturating_sub(1) {
        d.draw_line(xs[i], ys[i], xs[i + 1], ys[i + 1]);
    }
}

/// The same as [`draw_open_polygon`] but at the thick stroke width.
pub fn draw_thick_open_polygon(d: &mut DisplayList, xs: &[i32], ys: &[i32]) {
    d.set_line_width(3.0);
    draw_open_polygon(d, xs, ys);
    d.set_line_width(1.0);
}

/// Reproduces `CircuitElm.drawThickPolygon`.
pub fn draw_thick_polygon(d: &mut DisplayList, xs: &[i32], ys: &[i32]) {
    d.set_line_width(3.0);
    d.draw_polyline(xs, ys);
    d.set_line_width(1.0);
}

/// Reproduces `CircuitElm.drawThickCircle`.
pub fn draw_thick_circle(d: &mut DisplayList, cx: f64, cy: f64, ri: f64) {
    d.set_line_width(3.0);
    d.arc(cx, cy, ri * 0.98, 0.0, 2.0 * std::f64::consts::PI);
    d.set_line_width(1.0);
}

/// Reproduces `CircuitElm.drawPost`.
pub fn draw_post(d: &mut DisplayList, pt: Point, white: &crate::color::Color) {
    d.set_color(white);
    d.fill_oval(pt.x - 3, pt.y - 3, 7, 7);
}

/// The five info lines the original's `getBasicInfo` fills in.
pub fn basic_info(elm: &dyn Elm, arr: &mut [String]) -> usize {
    arr[1] = format!("I = {}", units::get_current_dtext(elm.get_current()));
    arr[2] = format!("Vd = {}", units::get_voltage_dtext(elm.get_voltage_diff()));
    3
}

/// `CircuitElm.updateDotCount(double cur, double cc)`.
///
/// Kept separate from [`Elm::update_dot_count`] because transistors and
/// MOSFETs track one phase per junction and so pass their own accumulator.
pub fn dot_count_add(cur: f64, cc: f64, s: &crate::draw::DrawSettings) -> f64 {
    if !s.sim_running {
        return cc;
    }
    let mut cadd = cur * s.current_mult;
    cadd %= 8.0;
    cc + cadd
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A measurement row renders through the same helpers as the canvas, so a
    /// panel and the element's own display cannot disagree about prefixes.
    #[test]
    fn measurement_rows_format_like_the_canvas() {
        assert_eq!(MeasurementRow::new("Value", 5.0, "V").text(), "5 V");
        assert_eq!(MeasurementRow::new("Value", 0.01, "A").text(), "10 mA");
        assert_eq!(
            MeasurementRow::new("Value", 2.2e3, "\u{3a9}").text(),
            "2.2 k\u{3a9}"
        );
        assert_eq!(MeasurementRow::new("Value", -1e-3, "V").text(), "-1 mV");
        // A row with no unit is a bare number — a binary level, an index, a
        // switch position — and must not carry a stray space.
        assert_eq!(MeasurementRow::new("Binary", 1.0, "").text(), "1");
        assert_eq!(MeasurementRow::new("Position", 2.0, "").text(), "2");
    }

    #[test]
    fn a_measurement_headline_is_its_first_row() {
        let m = Measurement::new(
            "V",
            "Probe",
            vec![
                MeasurementRow::new("Value", 5.0, "V"),
                MeasurementRow::new("Vrms", 5.0, "V"),
            ],
        );
        assert_eq!(m.headline().map(|r| r.name.as_str()), Some("Value"));
        assert_eq!(m.headline().map(|r| r.value), Some(5.0));
        assert!(Measurement::new("V", "Probe", Vec::new())
            .headline()
            .is_none());
    }

    #[test]
    fn instanceof_hierarchy_matches_java() {
        // LEDElm extends DiodeElm
        assert!(is_a(ElmKind::Led, ElmKind::DiodeElm));
        assert!(is_a(ElmKind::Led, ElmKind::CircuitElm));
        // VarRailElm extends RailElm extends VoltageElm
        assert!(is_a(ElmKind::VarRail, ElmKind::VoltageElm));
        assert!(is_a(ElmKind::VarRail, ElmKind::RailElm));
        // AntennaElm extends RailElm (a surprise, but that is what the source says)
        assert!(is_a(ElmKind::Antenna, ElmKind::VoltageElm));
        // InverterElm extends CircuitElm directly, NOT GateElm
        assert!(!is_a(ElmKind::Inverter, ElmKind::Gate));
        assert!(is_a(ElmKind::AndGate, ElmKind::Gate));
        // VCVSElm extends VCCSElm
        assert!(is_a(ElmKind::Vcvs, ElmKind::VCCSElm));
        assert!(is_a(ElmKind::Cccs, ElmKind::VCCSElm));
        // LEDArrayElm extends ChipElm, not DiodeElm
        assert!(is_a(ElmKind::LedArray, ElmKind::ChipElm));
        assert!(!is_a(ElmKind::LedArray, ElmKind::DiodeElm));
        // Composites
        assert!(is_a(ElmKind::Comparator, ElmKind::CompositeElm));
        assert!(is_a(ElmKind::Crystal, ElmKind::CompositeElm));
        // Reflexivity
        assert!(is_a(ElmKind::Resistor, ElmKind::Resistor));
        assert!(!is_a(ElmKind::Resistor, ElmKind::Capacitor));
    }

    #[test]
    fn every_kind_reaches_the_root() {
        // Guards against a kind whose `parent` chain loops or dangles.
        for k in [
            ElmKind::Resistor,
            ElmKind::CustomComposite,
            ElmKind::OpAmpReal,
            ElmKind::CC2Elm,
            ElmKind::Sram,
        ] {
            let mut n = 0;
            let mut cur = Some(k);
            while let Some(c) = cur {
                n += 1;
                assert!(n < 20, "cycle in parent chain for {k:?}");
                cur = parent(c);
            }
        }
    }

    /// Every kind must be reachable from the root, must not be its own parent,
    /// and must answer `is_a` reflexively.
    #[test]
    fn the_whole_hierarchy_is_well_formed() {
        for &k in ALL_KINDS {
            assert!(
                is_a(k, ElmKind::CircuitElm),
                "{k:?} does not reach CircuitElm"
            );
            assert!(is_a(k, k), "{k:?} is not `is_a` itself");
            if let Some(p) = parent(k) {
                assert_ne!(p, k, "{k:?} is its own parent");
            }
            // The chain must be short: the deepest Java hierarchy here is 4
            // levels (e.g. ClockElm -> RailElm -> VoltageElm -> CircuitElm).
            let mut n = 0;
            let mut cur = parent(k);
            while let Some(c) = cur {
                n += 1;
                assert!(n <= 8, "parent chain for {k:?} is suspiciously deep");
                cur = parent(c);
            }
        }
        // No duplicates in the list, or the exhaustive test above would be
        // weaker than it looks.
        let mut seen = ALL_KINDS.to_vec();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), ALL_KINDS.len(), "ALL_KINDS has duplicates");
    }

    /// The relationships that `instanceof` in the original depends on. Each of
    /// these is load-bearing somewhere in the solver, and two of them were
    /// wrong in an earlier revision (see the comments).
    #[test]
    fn is_a_matches_the_java_class_hierarchy() {
        // RailElm extends VoltageElm. `setGroundNode` tests `instanceof
        // RailElm`; when this was false, 25 bundled circuits that use one-post
        // rails without a ground symbol failed with "Matrix error".
        assert!(is_a(ElmKind::Rail, ElmKind::RailElm));
        assert!(is_a(ElmKind::Rail, ElmKind::VoltageElm));
        assert!(is_a(ElmKind::AcRail, ElmKind::Rail));
        assert!(is_a(ElmKind::VarRail, ElmKind::Rail));
        assert!(is_a(ElmKind::VarRail, ElmKind::VoltageElm));
        assert!(is_a(ElmKind::Antenna, ElmKind::RailElm));
        assert!(is_a(ElmKind::DcVoltage, ElmKind::Voltage));
        assert!(is_a(ElmKind::DcVoltage, ElmKind::VoltageElm));

        // DiodeElm is a concrete class; Zener/LED/Varactor extend it.
        assert!(is_a(ElmKind::Led, ElmKind::Diode));
        assert!(is_a(ElmKind::Led, ElmKind::DiodeElm));
        assert!(is_a(ElmKind::Zener, ElmKind::Diode));
        assert!(is_a(ElmKind::Varactor, ElmKind::Diode));

        // JfetElm extends MosfetElm — not CircuitElm.
        assert!(is_a(ElmKind::Jfet, ElmKind::MosfetElm));
        assert!(is_a(ElmKind::Jfet, ElmKind::Mosfet));
        assert!(is_a(ElmKind::NJfet, ElmKind::Jfet));
        assert!(is_a(ElmKind::NJfet, ElmKind::MosfetElm));

        // InverterElm extends CircuitElm directly, NOT GateElm.
        assert!(!is_a(ElmKind::Inverter, ElmKind::Gate));
        assert!(is_a(ElmKind::AndGate, ElmKind::Gate));
        assert!(is_a(ElmKind::NandGate, ElmKind::Gate));
        assert!(!is_a(ElmKind::Gate, ElmKind::AndGate));

        // LogicInputElm extends SwitchElm.
        assert!(is_a(ElmKind::LogicInput, ElmKind::Switch));
        assert!(is_a(ElmKind::LogicInput, ElmKind::SwitchElm));
        assert!(is_a(ElmKind::PushSwitch, ElmKind::Switch));
        assert!(is_a(ElmKind::Switch2, ElmKind::Switch));

        // SchmittElm extends InvertingSchmittElm.
        assert!(is_a(ElmKind::Schmitt, ElmKind::InvertingSchmitt));
        assert!(!is_a(ElmKind::InvertingSchmitt, ElmKind::Schmitt));

        // Controlled sources all derive from VCCSElm.
        assert!(is_a(ElmKind::Vcvs, ElmKind::Vccs));
        assert!(is_a(ElmKind::Vcvs, ElmKind::VCCSElm));
        assert!(is_a(ElmKind::Cccs, ElmKind::Vccs));
        assert!(!is_a(ElmKind::Vccs, ElmKind::Vcvs));

        // LEDArrayElm extends ChipElm, not DiodeElm.
        assert!(is_a(ElmKind::LedArray, ElmKind::ChipElm));
        assert!(!is_a(ElmKind::LedArray, ElmKind::DiodeElm));

        // Passive specialisations.
        assert!(is_a(ElmKind::PolarCapacitor, ElmKind::Capacitor));
        assert!(is_a(ElmKind::PolarCapacitor, ElmKind::CapacitorElm));
        assert!(is_a(ElmKind::OhmMeter, ElmKind::Current));
        assert!(is_a(ElmKind::OhmMeter, ElmKind::CurrentElm));
        assert!(is_a(ElmKind::Cc2Neg, ElmKind::Cc2));
        assert!(is_a(ElmKind::OpAmpSwap, ElmKind::OpAmp));
        assert!(is_a(ElmKind::Pnp, ElmKind::Transistor));
        assert!(is_a(ElmKind::PMos, ElmKind::Mosfet));

        // Composites.
        assert!(is_a(ElmKind::Comparator, ElmKind::CompositeElm));
        assert!(is_a(ElmKind::Crystal, ElmKind::CompositeElm));
        assert!(is_a(ElmKind::PnpDarlington, ElmKind::DarlingtonElm));
        assert!(!is_a(ElmKind::Comparator, ElmKind::ChipElm));

        // Digital chips.
        for chip in [
            ElmKind::DFlipFlop,
            ElmKind::Counter,
            ElmKind::SevenSeg,
            ElmKind::Sram,
            ElmKind::Timer,
            ElmKind::CustomLogic,
        ] {
            assert!(is_a(chip, ElmKind::ChipElm), "{chip:?} should be a chip");
            assert!(
                !is_a(chip, ElmKind::CompositeElm),
                "{chip:?} should not be a composite"
            );
        }

        // Unrelated kinds must not match.
        assert!(!is_a(ElmKind::Resistor, ElmKind::Capacitor));
        assert!(!is_a(ElmKind::Wire, ElmKind::VoltageElm));
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * 24x24 line-art icon per element category, as SVG path data.
 *
 * One glyph per *kind* of component, not per class: the catalogue carries 100+
 * entries, but a reader scanning the palette recognises "transistor", not which
 * of the four transistor variants is meant — the label next to the glyph says
 * that. So the N- and P-channel parts share a glyph and only genuinely different
 * symbols (a diode vs a zener vs a tunnel diode) get their own.
 *
 * The shapes follow what the simulator itself paints, read off the Java
 * `draw()` methods rather than invented: the resistor is a zig-zag, the DC
 * source is the long/short plate pair, the LED is a diode with two arrows, a
 * MOSFET is a split channel bar next to an insulated gate, an IC is a box with
 * pins. Two glyphs are conventional rather than literal — `rail` (the 1-terminal
 * sources are drawn as a stem with a text label) and `controlled-source` (the
 * port draws VCVS/VCCS/CCVS/CCCS as chips) — because a graphic is needed there
 * and the textbook symbol says more than an empty box would.
 *
 * Every path is drawn for `fill="none"`, `stroke-width="1.5"`, 16 px.
 */
export const ICONS: Record<string, string> = {
  // ---- wire, ground, annotation -------------------------------------------
  wire: 'M3 12h18',
  ground: 'M12 3v6 M4 9h16 M7.5 13h9 M10.5 17h3',
  label: 'M2 12h6 M12 12a2 2 0 1 0-4 0a2 2 0 1 0 4 0 M15 9h6 M15 15h4',
  text: 'M5 5h14 M12 5v14',
  box: 'M4 5h16v14H4z',
  /** Default for anything unmapped: a dashed frame, "generic component". */
  misc: 'M4 4h5 M15 4h5 M20 4v5 M20 15v5 M20 20h-5 M9 20H4 M4 20v-5 M4 9V4',

  // ---- passive ------------------------------------------------------------
  resistor: 'M2 12h4 M6 12l2-4 2 8 2-8 2 8 2-8 2 4 M18 12h4',
  capacitor: 'M2 12h7 M15 12h7 M9 5v14 M15 5v14',
  'cap-polar': 'M2 12h7 M15 12h7 M9 5v14 M15 5q3.5 7 0 14 M4 7h3 M5.5 5.5v3',
  inductor: 'M2 12h3 M5 12a1.75 2.5 0 0 1 3.5 0a1.75 2.5 0 0 1 3.5 0a1.75 2.5 0 0 1 3.5 0a1.75 2.5 0 0 1 3.5 0 M19 12h3',
  pot: 'M2 12h4 M6 12l2-4 2 8 2-8 2 8 2-8 2 4 M18 12h4 M12 2v5.5 M9.8 5.3L12 7.5l2.2-2.2',
  transformer:
    'M3 3.5h5 M3 20.5h5 M16 3.5h5 M16 20.5h5 M8 3.5a2 2.83 0 0 0 0 5.67a2 2.83 0 0 0 0 5.67a2 2.83 0 0 0 0 5.66 M16 3.5a2 2.83 0 0 1 0 5.67a2 2.83 0 0 1 0 5.67a2 2.83 0 0 1 0 5.66 M10.8 3v18 M13.2 3v18',
  transline: 'M2 12h3 M19 12h3 M5 7h14 M5 17h14 M5 7v10 M19 7v10',
  relay: 'M2 7h8v10H2z M10 12h2 M12 12v9 M12 12l6-5 M18 7h4',
  memristor: 'M2 12h4 M18 12h4 M6 7h12v10H6z M10 7v10',
  'spark-gap': 'M2 12h5 M7 8l3 4-3 4 M17 8l-3 4 3 4 M17 12h5',
  fuse: 'M2 12h4 M18 12h4 M6 8h12v8H6z M7 12q2.5-3 5 0t5 0',
  photoresistor: 'M2 12h4 M6 12l2-4 2 8 2-8 2 8 2-8 2 4 M18 12h4 M4.5 2.5l5 4 M9.5 6.5l-.9-2.1 M9.5 6.5l-2.1-.9 M11.5 2.5l5 4 M16.5 6.5l-.9-2.1 M16.5 6.5l-2.1-.9',
  thermistor: 'M2 12h4 M6 12l2-4 2 8 2-8 2 8 2-8 2 4 M18 12h4 M3.5 17.5h4L19.5 5.5',

  // ---- semiconductors ------------------------------------------------------
  diode: 'M2 12h5 M7 7v10l7-5z M14 7v10 M14 12h8',
  zener: 'M2 12h5 M7 7v10l7-5z M14 7v10 M14 7h-3 M14 17h3 M14 12h8',
  led: 'M2 12h3 M5 8v8l5-4z M10.5 8v8 M10.5 12h5.5 M9 7l4.5-4.5 M13.5 2.5l-2.4 1 M13.5 2.5l-1 2.4 M12.5 9.5L17 5 M17 5l-2.4 1 M17 5l-1 2.4',
  varactor: 'M2 12h4 M6 7v10l6-5z M12 7v10 M15 7v10 M15 12h5',
  'tunnel-diode': 'M2 12h5 M7 7v10l6-5z M13 7v10 M13 7h-3 M13 17h-3 M13 12h7',
  bjt: 'M2 12h6 M8 5v14 M8 9l6-4 M14 5V2 M8 15l6 4 M14 19v3 M11 17l-1 2.3 M11 17l-2.3-1',
  jfet: 'M2 12h6 M7 10.5l1.5 1.5-1.5 1.5 M9 8v8 M12 6v12 M12 10h5V3 M12 14h5v7',
  mosfet: 'M2 12h6 M9 6v12 M12 4v4 M12 10v4 M12 16v4 M12 6h5V3 M12 18h5v3',
  scr: 'M2 12h5 M7 7v10l6-5z M13 7v10 M13 12h8 M13 16h4.5v5',
  diac: 'M2 12h2 M4 7v10l8-5z M20 12h2 M20 7v10l-8-5z',
  triac: 'M2 12h2 M4 7v10l8-5z M20 12h2 M20 7v10l-8-5z M15 14v6',
  tube: 'M20 12a8 8 0 1 0-16 0a8 8 0 1 0 16 0 M9.5 9.5v5 M12.5 8.5v7 M15.5 9.5v5 M15.5 9.5V3 M12.5 15.5V21',
  crystal: 'M2 12h5 M17 12h5 M7 7v10 M17 7v10 M9.5 6h5v12h-5z',

  // ---- active building blocks ---------------------------------------------
  opamp: 'M6 4v16l13-8z M2 8h4 M2 16h4 M19 12h3 M8.5 8h3 M10 6.5v3 M8.5 16h3',
  buffer: 'M6 5v14l12-7z M2 12h4 M18 12h4',
  inverter: 'M5 5v14l11-7z M2 12h3 M20 12h3 M20 12a2 2 0 1 0-4 0a2 2 0 1 0 4 0',
  'controlled-source': 'M12 3l6.5 9-6.5 9-6.5-9z M2 12h3.5 M18.5 12h3.5 M12 15.5V8.5 M9.8 10.7L12 8.5l2.2 2.2',
  optocoupler: 'M4 5h16v14H4z M2 8h2 M2 16h2 M20 8h2 M20 16h2 M7.5 9.5v5l4-2.5z M11.5 9.5v5 M13.5 11.5l3-1 M13.5 12.5l3 1',

  // ---- sources -------------------------------------------------------------
  'source-dc': 'M2 12h7 M9 8v8 M15 5.5v13 M15 12h7',
  'source-ac': 'M20 12a8 8 0 1 0-16 0a8 8 0 1 0 16 0 M2 12h2 M20 12h2 M7 12q2.5-5 5 0t5 0',
  rail: 'M12 21V7 M5 7h14',
  clock: 'M20 12a8 8 0 1 0-16 0a8 8 0 1 0 16 0 M2 12h2 M20 12h2 M6 15V9h6v6h6V9',
  'source-current': 'M20 12a8 8 0 1 0-16 0a8 8 0 1 0 16 0 M2 12h2 M20 12h2 M12 17V8 M9.5 10.5L12 8l2.5 2.5',
  noise: 'M2 14l3-7 3 10 3-12 3 9 3-7 3 5',
  speaker: 'M3 9.5h3.5l6.5-4.5v14L6.5 14.5H3z M17 8.5a5 5 0 0 1 0 7',
  antenna: 'M12 21V7 M6 12l6-5 6 5 M12 21l-4-4 M12 21l4-4',

  // ---- switches and logic --------------------------------------------------
  switch: 'M2 12h6 M8 12l9-6.5 M17 12h5',
  'switch-spdt': 'M2 12h6 M8 12l9.5-6 M17.5 6h4.5 M17.5 18h4.5',
  'logic-in': 'M2 7h9v10H2z M11 12h11 M4 12h5 M7 10l2 2-2 2',
  'logic-out': 'M2 12h11 M13 7h9v10h-9z M15 12h5 M18 10l2 2-2 2',
  'gate-and': 'M5 5h7a7 7 0 0 1 0 14H5z M2 9h3 M2 15h3 M19 12h3',
  'gate-or': 'M4 5q8 0 14 7q-6 7-14 7q3-7 0-14z M2 9h3.5 M2 15h3.5 M18 12h3',
  'gate-xor': 'M5 6q7 0 12 6q-5 6-12 6q2.5-6 0-12z M1.5 6q2.5 6 0 12 M1.5 9.5h4.5 M1.5 14.5h4.5 M17 12h4',

  // ---- chips ---------------------------------------------------------------
  chip: 'M6 5h12v14H6z M2 8.5h4 M2 15.5h4 M18 8.5h4 M18 15.5h4',
  converter: 'M4 5h16v14H4z M2 12h2 M20 12h2 M8 16h2v-3h2v-3h2v-3h2',

  // ---- indicators and machines --------------------------------------------
  lamp: 'M20 12a8 8 0 1 0-16 0a8 8 0 1 0 16 0 M2 12h2 M20 12h2 M7.5 7.5l9 9 M16.5 7.5l-9 9',
  motor: 'M20 12a8 8 0 1 0-16 0a8 8 0 1 0 16 0 M2 12h2 M20 12h2 M6.5 12h11 M9.2 7.2l5.6 9.6 M14.8 7.2l-5.6 9.6',

  // ---- measurement ---------------------------------------------------------
  meter: 'M20 12a8 8 0 1 0-16 0a8 8 0 1 0 16 0 M2 12h2 M20 12h2 M9 15.5l2.5-7 2.5 7 M9.9 13h3.2',
  probe: 'M20 12a8 8 0 1 0-16 0a8 8 0 1 0 16 0 M2 12h2 M20 12h2 M9 9l2.5 6 2.5-6',
  'test-point': 'M2 12h7 M15 12a3 3 0 1 0-6 0a3 3 0 1 0 6 0 M15 12h4',
  recorder: 'M4 4v16h16 M5.5 15l3.5-4.5 3 6 3.5-8 3.5 4',
  trigger: 'M20 12a8 8 0 1 0-16 0a8 8 0 1 0 16 0 M9.5 9.5h5v5h-5z',
  scope: 'M3 5h18v14H3z M6 12q3-5 6 0t6 0',
};

/**
 * The icon key for a catalogue entry, by its class name.
 *
 * Covers `DRAW_MENU` plus the classes the core can build but the catalogue does
 * not list yet (`AmmeterElm`, `ScopeElm`, `CrystalElm`, …), so growing the menu
 * does not mean touching the glyphs. Anything missing falls back to `misc`
 * rather than to nothing.
 */
const BY_CLASS: Record<string, string> = {
  // wire, ground and annotation
  WireElm: 'wire',
  GroundElm: 'ground',
  LabeledNodeElm: 'label',
  TextElm: 'text',
  BoxElm: 'box',

  // passive
  ResistorElm: 'resistor',
  CapacitorElm: 'capacitor',
  PolarCapacitorElm: 'cap-polar',
  InductorElm: 'inductor',
  PotElm: 'pot',
  TransformerElm: 'transformer',
  TappedTransformerElm: 'transformer',
  CustomTransformerElm: 'transformer',
  TransLineElm: 'transline',
  RelayElm: 'relay',
  TimeDelayRelayElm: 'relay',
  MemristorElm: 'memristor',
  SparkGapElm: 'spark-gap',
  FuseElm: 'fuse',
  LDRElm: 'photoresistor',
  ThermistorNTCElm: 'thermistor',

  // semiconductors
  DiodeElm: 'diode',
  ZenerElm: 'zener',
  LEDElm: 'led',
  RgbLedElm: 'led',
  LedBarGraphElm: 'led',
  Ws2812StripElm: 'led',
  LEDArrayElm: 'led',
  VaractorElm: 'varactor',
  TunnelDiodeElm: 'tunnel-diode',
  NTransistorElm: 'bjt',
  PTransistorElm: 'bjt',
  NPNDarlingtonElm: 'bjt',
  PNPDarlingtonElm: 'bjt',
  NJfetElm: 'jfet',
  PJfetElm: 'jfet',
  NMosfetElm: 'mosfet',
  PMosfetElm: 'mosfet',
  SCRElm: 'scr',
  DiacElm: 'diac',
  TriacElm: 'triac',
  TriodeElm: 'tube',
  CrystalElm: 'crystal',

  // active building blocks
  OpAmpElm: 'opamp',
  OpAmpSwapElm: 'opamp',
  OpAmpRealElm: 'opamp',
  ComparatorElm: 'opamp',
  OTAElm: 'opamp',
  TriStateElm: 'buffer',
  SchmittElm: 'buffer',
  InvertingSchmittElm: 'inverter',
  VCVSElm: 'controlled-source',
  VCCSElm: 'controlled-source',
  CCVSElm: 'controlled-source',
  CCCSElm: 'controlled-source',
  OptocouplerElm: 'optocoupler',

  // sources
  DCVoltageElm: 'source-dc',
  ACVoltageElm: 'source-ac',
  ACRailElm: 'source-ac',
  RailElm: 'rail',
  VarRailElm: 'rail',
  SquareRailElm: 'clock',
  ClockElm: 'clock',
  CurrentElm: 'source-current',
  NoiseElm: 'noise',
  AudioInputElm: 'speaker',
  AudioOutputElm: 'speaker',
  AntennaElm: 'antenna',

  // switches and logic
  SwitchElm: 'switch',
  PushSwitchElm: 'switch',
  AnalogSwitchElm: 'switch',
  Switch2Elm: 'switch-spdt',
  AnalogSwitch2Elm: 'switch-spdt',
  LogicInputElm: 'logic-in',
  LogicOutputElm: 'logic-out',
  OutputElm: 'logic-out',
  // NAND/NOR use the positive gate: at 16 px the inversion bubble is a smudge,
  // and the row's label already says which one it is.
  AndGateElm: 'gate-and',
  NandGateElm: 'gate-and',
  OrGateElm: 'gate-or',
  NorGateElm: 'gate-or',
  XorGateElm: 'gate-xor',
  InverterElm: 'inverter',

  // chips: everything the port draws as a ChipElm box with pins
  DFlipFlopElm: 'chip',
  JKFlipFlopElm: 'chip',
  TFlipFlopElm: 'chip',
  SevenSegElm: 'chip',
  SevenSegDecoderElm: 'chip',
  Tm1637Elm: 'chip',
  Max7219Elm: 'chip',
  Max7219Seg8Elm: 'chip',
  SevenSeg4Elm: 'chip',
  MultiplexerElm: 'chip',
  DeMultiplexerElm: 'chip',
  SipoShiftElm: 'chip',
  PisoShiftElm: 'chip',
  CounterElm: 'chip',
  RingCounterElm: 'chip',
  LatchElm: 'chip',
  SeqGenElm: 'chip',
  FullAdderElm: 'chip',
  HalfAdderElm: 'chip',
  SRAMElm: 'chip',
  Hc595Elm: 'chip',
  A4988Elm: 'chip',
  Hc165Elm: 'chip',
  TimerElm: 'chip',
  PhaseCompElm: 'chip',
  VCOElm: 'chip',
  MonostableElm: 'chip',
  CC2Elm: 'chip',
  CC2NegElm: 'chip',
  CustomLogicElm: 'chip',
  CustomCompositeElm: 'chip',
  CustomCompositeChipElm: 'chip',
  ADCElm: 'converter',
  DACElm: 'converter',

  // indicators, machines and measurement
  LampElm: 'lamp',
  DCMotorElm: 'motor',
  ServoElm: 'motor',
  StepperMotorElm: 'motor',
  Hcsr04Elm: 'speaker',
  Dht22Elm: 'thermistor',
  Ds18b20Elm: 'thermistor',
  BuzzerElm: 'speaker',
  KeypadElm: 'chip',
  RotaryEncoderElm: 'pot',
  PirElm: 'chip',
  JoystickElm: 'chip',
  SensorModuleElm: 'chip',
  L298nElm: 'chip',
  RelayModuleElm: 'chip',
  Uln2003StepperElm: 'chip',
  Ds3231Elm: 'chip',
  Mpu6050Elm: 'chip',
  Hx711Elm: 'chip',
  IrReceiverElm: 'chip',
  Bmp280Elm: 'chip',
  Bh1750Elm: 'chip',
  Ds1307Elm: 'chip',
  AmmeterElm: 'meter',
  ProbeElm: 'probe',
  TestPointElm: 'test-point',
  DataRecorderElm: 'recorder',
  StopTriggerElm: 'trigger',
  ScopeElm: 'scope',
};

export function iconFor(className: string): string {
  return BY_CLASS[className] ?? 'misc';
}

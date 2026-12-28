// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The catalogue behind the Draw menu.
 *
 * The labels and the grouping are the original's (`CirSim.composeMainMenu`), so
 * long-time users find components where they expect them. The class names are
 * the ones `circuit_core::elm::registry::construct_element` accepts — the list
 * is deliberately *not* generated from the Rust registry, because the menu also
 * carries presentation (order, grouping, translated labels) that the core has
 * no opinion about.
 *
 * Only classes the port can actually construct appear here; the original's
 * unported entries (`SweepElm`, `AmmeterElm`, `CrystalElm`, ...) are omitted
 * rather than shown as dead menu items.
 */

export interface ElementEntry {
  /** Java class name, as accepted by `Sim.startAdd`. */
  className: string;
  /** English label, also the i18n key. */
  label: string;
}

export interface ElementGroup {
  label: string;
  entries: ElementEntry[];
}

export type MenuNode = ElementEntry | ElementGroup;

export function isGroup(node: MenuNode): node is ElementGroup {
  return (node as ElementGroup).entries !== undefined;
}

export const DRAW_MENU: MenuNode[] = [
  { className: 'WireElm', label: 'Add Wire' },
  { className: 'ResistorElm', label: 'Add Resistor' },
  {
    label: 'Passive Components',
    entries: [
      { className: 'CapacitorElm', label: 'Add Capacitor' },
      { className: 'PolarCapacitorElm', label: 'Add Capacitor (polarized)' },
      { className: 'InductorElm', label: 'Add Inductor' },
      { className: 'SwitchElm', label: 'Add Switch' },
      { className: 'PushSwitchElm', label: 'Add Push Switch' },
      { className: 'Switch2Elm', label: 'Add SPDT Switch' },
      { className: 'PotElm', label: 'Add Potentiometer' },
      { className: 'TransformerElm', label: 'Add Transformer' },
      { className: 'TappedTransformerElm', label: 'Add Tapped Transformer' },
      { className: 'TransLineElm', label: 'Add Transmission Line' },
      { className: 'RelayElm', label: 'Add Relay' },
      { className: 'MemristorElm', label: 'Add Memristor' },
      { className: 'SparkGapElm', label: 'Add Spark Gap' },
      { className: 'FuseElm', label: 'Add Fuse' },
      { className: 'CustomTransformerElm', label: 'Add Custom Transformer' },
      { className: 'LDRElm', label: 'Add Photoresistor' },
      { className: 'ThermistorNTCElm', label: 'Add Thermistor' },
    ],
  },
  {
    label: 'Inputs and Sources',
    entries: [
      { className: 'GroundElm', label: 'Add Ground' },
      { className: 'DCVoltageElm', label: 'Add Voltage Source (2-terminal)' },
      { className: 'ACVoltageElm', label: 'Add A/C Voltage Source (2-terminal)' },
      { className: 'RailElm', label: 'Add Voltage Source (1-terminal)' },
      { className: 'ACRailElm', label: 'Add A/C Voltage Source (1-terminal)' },
      { className: 'SquareRailElm', label: 'Add Square Wave Source (1-terminal)' },
      { className: 'ClockElm', label: 'Add Clock' },
      { className: 'VarRailElm', label: 'Add Variable Voltage' },
      { className: 'CurrentElm', label: 'Add Current Source' },
      { className: 'NoiseElm', label: 'Add Noise Generator' },
      { className: 'AudioInputElm', label: 'Add Audio Input' },
    ],
  },
  {
    label: 'Outputs and Labels',
    entries: [
      { className: 'OutputElm', label: 'Add Analog Output' },
      { className: 'LEDElm', label: 'Add LED' },
      { className: 'LEDArrayElm', label: 'Add LED Array' },
      { className: 'LampElm', label: 'Add Lamp' },
      { className: 'TextElm', label: 'Add Text' },
      { className: 'BoxElm', label: 'Add Box' },
      { className: 'ProbeElm', label: 'Add Voltmeter/Scope Probe' },
      { className: 'LabeledNodeElm', label: 'Add Labeled Node' },
      { className: 'AudioOutputElm', label: 'Add Audio Output' },
      { className: 'DCMotorElm', label: 'Add DC Motor' },
    ],
  },
  {
    label: 'Active Components',
    entries: [
      { className: 'DiodeElm', label: 'Add Diode' },
      { className: 'ZenerElm', label: 'Add Zener Diode' },
      { className: 'NTransistorElm', label: 'Add Transistor (bipolar, NPN)' },
      { className: 'PTransistorElm', label: 'Add Transistor (bipolar, PNP)' },
      { className: 'NMosfetElm', label: 'Add MOSFET (N-Channel)' },
      { className: 'PMosfetElm', label: 'Add MOSFET (P-Channel)' },
      { className: 'NJfetElm', label: 'Add JFET (N-Channel)' },
      { className: 'PJfetElm', label: 'Add JFET (P-Channel)' },
      { className: 'SCRElm', label: 'Add SCR' },
      { className: 'DiacElm', label: 'Add DIAC' },
      { className: 'TriacElm', label: 'Add TRIAC' },
      { className: 'NPNDarlingtonElm', label: 'Add Darlington Pair (NPN)' },
      { className: 'PNPDarlingtonElm', label: 'Add Darlington Pair (PNP)' },
      { className: 'VaractorElm', label: 'Add Varactor/Varicap' },
      { className: 'TunnelDiodeElm', label: 'Add Tunnel Diode' },
      { className: 'TriodeElm', label: 'Add Triode' },
    ],
  },
  {
    label: 'Active Building Blocks',
    entries: [
      { className: 'OpAmpElm', label: 'Add Op Amp (ideal, - on top)' },
      { className: 'OpAmpSwapElm', label: 'Add Op Amp (ideal, + on top)' },
      { className: 'OpAmpRealElm', label: 'Add Op Amp (real)' },
      { className: 'AnalogSwitchElm', label: 'Add Analog Switch (SPST)' },
      { className: 'AnalogSwitch2Elm', label: 'Add Analog Switch (SPDT)' },
      { className: 'TriStateElm', label: 'Add Tristate Buffer' },
      { className: 'SchmittElm', label: 'Add Schmitt Trigger' },
      { className: 'InvertingSchmittElm', label: 'Add Schmitt Trigger (Inverting)' },
      { className: 'CC2Elm', label: 'Add CCII+' },
      { className: 'CC2NegElm', label: 'Add CCII-' },
      { className: 'ComparatorElm', label: 'Add Comparator (Hi-Z/GND output)' },
      { className: 'OTAElm', label: 'Add OTA (LM13700 style)' },
      { className: 'VCVSElm', label: 'Add Voltage-Controlled Voltage Source' },
      { className: 'VCCSElm', label: 'Add Voltage-Controlled Current Source' },
      { className: 'CCVSElm', label: 'Add Current-Controlled Voltage Source' },
      { className: 'CCCSElm', label: 'Add Current-Controlled Current Source' },
      { className: 'OptocouplerElm', label: 'Add Optocoupler' },
      { className: 'TimeDelayRelayElm', label: 'Add Time Delay Relay' },
    ],
  },
  {
    label: 'Logic Gates, Input and Output',
    entries: [
      { className: 'LogicInputElm', label: 'Add Logic Input' },
      { className: 'LogicOutputElm', label: 'Add Logic Output' },
      { className: 'InverterElm', label: 'Add Inverter' },
      { className: 'NandGateElm', label: 'Add NAND Gate' },
      { className: 'NorGateElm', label: 'Add NOR Gate' },
      { className: 'AndGateElm', label: 'Add AND Gate' },
      { className: 'OrGateElm', label: 'Add OR Gate' },
      { className: 'XorGateElm', label: 'Add XOR Gate' },
    ],
  },
  {
    label: 'Digital Chips',
    entries: [
      { className: 'DFlipFlopElm', label: 'Add D Flip-Flop' },
      { className: 'JKFlipFlopElm', label: 'Add JK Flip-Flop' },
      { className: 'TFlipFlopElm', label: 'Add T Flip-Flop' },
      { className: 'SevenSegElm', label: 'Add 7 Segment LED' },
      { className: 'SevenSegDecoderElm', label: 'Add 7 Segment Decoder' },
      { className: 'MultiplexerElm', label: 'Add Multiplexer' },
      { className: 'DeMultiplexerElm', label: 'Add Demultiplexer' },
      { className: 'SipoShiftElm', label: 'Add SIPO shift register' },
      { className: 'PisoShiftElm', label: 'Add PISO shift register' },
      { className: 'CounterElm', label: 'Add Counter' },
      { className: 'RingCounterElm', label: 'Add Ring Counter' },
      { className: 'LatchElm', label: 'Add Latch' },
      { className: 'SeqGenElm', label: 'Add Sequence generator' },
      { className: 'FullAdderElm', label: 'Add Full Adder' },
      { className: 'HalfAdderElm', label: 'Add Half Adder' },
      { className: 'SRAMElm', label: 'Add Static RAM' },
    ],
  },
  {
    label: 'Analog and Hybrid Chips',
    entries: [
      { className: 'TimerElm', label: 'Add 555 Timer' },
      { className: 'PhaseCompElm', label: 'Add Phase Comparator' },
      { className: 'DACElm', label: 'Add DAC' },
      { className: 'ADCElm', label: 'Add ADC' },
      { className: 'VCOElm', label: 'Add VCO' },
      { className: 'MonostableElm', label: 'Add Monostable' },
    ],
  },
  {
    label: 'Microcontrollers',
    entries: [
      { className: 'ArduinoUnoElm', label: 'Add Arduino Uno' },
      { className: 'ArduinoNanoElm', label: 'Add Arduino Nano' },
      { className: 'Esp32c3DevKitElm', label: 'Add ESP32-C3 DevKitM-1' },
      { className: 'Esp32c3SuperMiniElm', label: 'Add ESP32-C3 Super Mini' },
      { className: 'RaspberryPiPicoElm', label: 'Add Raspberry Pi Pico' },
      { className: 'Lcd1602I2cElm', label: 'Add LCD 16x2 (I2C)' },
      { className: 'Lcd2004I2cElm', label: 'Add LCD 20x4 (I2C)' },
      { className: 'Ssd1306Elm', label: 'Add SSD1306 OLED (I2C)' },
      { className: 'Sh1107Elm', label: 'Add SH1107 OLED 128x128 (I2C)' },
      { className: 'Lcd1602Elm', label: 'Add LCD 16x2' },
      { className: 'Lcd2004Elm', label: 'Add LCD 20x4' },
      { className: 'RgbLedElm', label: 'Add RGB LED' },
      { className: 'LedBarGraphElm', label: 'Add LED Bar Graph' },
      { className: 'Ws2812StripElm', label: 'Add WS2812 LED Strip' },
      { className: 'Tm1637Elm', label: 'Add TM1637 4-Digit Display' },
      { className: 'Max7219Elm', label: 'Add MAX7219 8x8 LED Matrix' },
      { className: 'Max7219Seg8Elm', label: 'Add MAX7219 8-Digit 7-Segment Display' },
      { className: 'SevenSeg4Elm', label: 'Add 4-Digit 7-Segment Display' },
      { className: 'Hc595Elm', label: 'Add 74HC595 Shift Register' },
      { className: 'Hc165Elm', label: 'Add 74HC165 Shift Register' },
      { className: 'ServoElm', label: 'Add Servo' },
      { className: 'StepperMotorElm', label: 'Add Stepper Motor' },
      { className: 'A4988Elm', label: 'Add A4988 Stepper Driver' },
      { className: 'Hcsr04Elm', label: 'Add HC-SR04 Ultrasonic Sensor' },
      { className: 'Dht22Elm', label: 'Add DHT22 Temperature and Humidity Sensor' },
      { className: 'Ds18b20Elm', label: 'Add DS18B20 Temperature Sensor' },
      { className: 'BuzzerElm', label: 'Add Buzzer' },
      { className: 'KeypadElm', label: 'Add 4x4 Keypad' },
      { className: 'RotaryEncoderElm', label: 'Add Rotary Encoder' },
      { className: 'PirElm', label: 'Add PIR Motion Sensor' },
      { className: 'JoystickElm', label: 'Add Joystick' },
      { className: 'SensorModuleElm', label: 'Add Sensor Module (AO/DO)' },
      { className: 'L298nElm', label: 'Add L298N Motor Driver' },
      { className: 'RelayModuleElm', label: 'Add Relay Module' },
      { className: 'Uln2003StepperElm', label: 'Add 28BYJ-48 Stepper with ULN2003' },
      { className: 'Ds3231Elm', label: 'Add DS3231 Real-Time Clock' },
      { className: 'Mpu6050Elm', label: 'Add MPU-6050 Accelerometer and Gyroscope' },
      { className: 'Hx711Elm', label: 'Add HX711 Load Cell Amplifier' },
      { className: 'IrReceiverElm', label: 'Add IR Receiver and Remote' },
      { className: 'Bmp280Elm', label: 'Add BMP280 Pressure Sensor' },
      { className: 'Bh1750Elm', label: 'Add BH1750 Light Sensor' },
      { className: 'Ds1307Elm', label: 'Add DS1307 Real-Time Clock' },
    ],
  },
];

/**
 * Pointer modes the original exposes in the Draw menu's "Drag" submenu.
 *
 * These are not elements: they pick how a drag behaves, and the core's
 * `setMouseMode` names them exactly (`MouseMode::from_name`).
 */
export const MODE_ENTRIES: { mode: string; label: string; hint?: string }[] = [
  { mode: 'DragAll', label: 'Drag All', hint: '(Alt-drag)' },
  { mode: 'DragRow', label: 'Drag Row', hint: '(A-S-drag)' },
  { mode: 'DragColumn', label: 'Drag Column', hint: '(A-M-drag)' },
  { mode: 'DragSelected', label: 'Drag Selected' },
  { mode: 'DragPost', label: 'Drag Post', hint: '(Ctrl-drag)' },
  { mode: 'Select', label: 'Select/Drag Sel', hint: '(space or Shift-drag)' },
];

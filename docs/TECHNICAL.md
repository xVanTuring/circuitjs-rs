# Technical overview — circuitjs-rs

The implementer's companion to [`README.md`](../README.md): build and test commands,
status, fidelity to the original, how the boards and parts are modelled, and the
source layout. Paths are relative to the repository root.

A Rust port of [CircuitJS1](https://github.com/pfalstad/circuitjs1), the electronic
circuit simulator originally written by Paul Falstad as a Java applet and adapted
for the browser by Iain Sharp.

The port is split so that **one simulation core drives any number of GUIs**:

```
circuitjs-rs/
├── crates/circuit-core/   the simulation, document format and view/editor model.
│                          No platform dependencies — compiles for native and wasm.
├── crates/circuit-wasm/   a wasm-bindgen wrapper exposing the core to JavaScript
├── web/                   the reference front-end (Vite + TypeScript + Canvas2D)
├── web-next/              the modern front-end (Svelte 5 + Vite + TypeScript)
└── scripts/               the shared asset sync both front-ends call
```

`web/` is the **reference front-end**: it is where the core's behaviour is verified
end to end (`node scripts/smoke.mjs` is the acceptance command) and the base the
modern UI is migrated from — the interaction model and the drawing are carried
across, not reinvented. Keep it working and complete; a capability the core is
missing should be added to the core (or `crates/circuit-wasm`) so this front-end
can use it, rather than worked around or duplicated in the other one.

`web-next/` is that migration in progress: a docked chart panel with per-scope
oscilloscopes (time domain, spectrum and X-Y), a measurement panel, a searchable
element palette, a command palette and a shortcut sheet, over the same core and the
same gesture protocol. It is *not* a replacement yet — the two are held to the same
behaviour, and only `web/`'s smoke test is the contract.

The original Java, kept alongside as the reference, lives in `../circuitjs1/`.

**Live demo: <https://xvanturing.github.io/circuitjs-rs/>** — `web-next/`, built and
published by `.github/workflows/pages.yml` on every push to `main`. The workflow
takes the example circuits from a pinned commit of `sharpie7/circuitjs1`.

## Quick start

```bash
# The core: simulation, parser, editor model. ~1490 tests.
cargo test -p circuit-core

# Coverage / health report over the 330 bundled example circuits.
cargo run --release -p circuit-core --example corpus_report

# The wasm binding.
cargo test -p circuit-wasm
wasm-pack build crates/circuit-wasm --target web --out-dir ../../web/pkg

# The browser front-ends.
cd web
npm install
npm run dev                      # http://localhost:5173
npm run typecheck && npm run build
node scripts/smoke.mjs           # headless Playwright checks against dist/

cd web-next
npm install
npm run dev                      # http://localhost:5174
npm run typecheck && npm run build
node scripts/smoke.mjs           # the same kind of checks, for this front-end
```

`scripts/sync-assets.mjs` copies `setuplist.txt` and the 330 example circuits out of
`../circuitjs1/src/com/lushprojects/circuitjs1/public/` into a front-end's
`public/`; it runs automatically before `dev` and `build` (both front-ends call it
with `--root`, and it is a no-op when they are already current). Point
`CIRCUITJS1_DIR` at a different checkout if yours is elsewhere. The wasm module is
built once, into `web/pkg/`, and both front-ends read it from there:

```bash
wasm-pack build crates/circuit-wasm --target web --out-dir ../../web/pkg
```

## Status

| | |
|---|---|
| Dump types | **all of them** — 96 types, 100 % of element lines in the corpus recognised, plus original elements with no Java counterpart: an Arduino Uno (`217`), I²C character LCDs in 16×2 (`218`) and 20×4 (`219`), an RGB LED (`220`), a 10-segment LED bar graph (`221`), a 74HC595 shift register (`222`), a servo (`223`), parallel-wired character LCDs in 16×2 (`224`) and 20×4 (`225`), a bipolar stepper motor (`226`), an A4988 stepper driver (`227`), an HC-SR04 ultrasonic sensor (`228`), a 74HC165 shift register (`229`), a DHT22 temperature and humidity sensor (`230`), an ESP32-C3-DevKitM-1 (`231`), a WS2812 LED strip (`232`), an ESP32-C3 Super Mini (`233`), a DS18B20 1-Wire temperature sensor (`234`), an SSD1306 I²C OLED module (`235`), a TM1637 4-digit display module (`236`), a MAX7219 8×8 LED matrix module (`237`), a passive or active buzzer (`238`), a multiplexed 4-digit seven-segment display (`239`), a Raspberry Pi Pico (`240`), a 4×4 keypad (`243`), a rotary encoder (`244`), an Arduino Nano (`245`), a DS3231 real-time clock (`246`), an MPU-6050 accelerometer and gyroscope (`247`), an HX711 load-cell amplifier with its load cell (`248`), an IR receiver with its remote (`249`; `250` is left unused), a BMP280 pressure and temperature sensor (`251`), a BH1750 light sensor (`252`), a PIR motion sensor (`253`), a two-axis joystick (`254`), an L298N dual H-bridge motor driver (`255`), a 28BYJ-48 stepper on its ULN2003 board (`256`), a DS1307 real-time clock (`257`) and the kits' analog sensor modules with AO and DO outputs — MQ-2 gas, soil moisture, rain, flame, sound, photoresistor (`258`), a one-channel relay module (`259`), a MAX7219 8-digit seven-segment display module (`260`), and a Grove SH1107 128×128 I²C OLED module (`261`) |
| Example circuits | 329/330 analyse and run clean (the 330th, `blank.txt`, has no elements); 0 stop messages, 0 panics |
| Rendering | every bundled circuit renders without panicking |
| Tests | 1489 in `circuit-core` (unit + integration: physics with hand-derived expectations, invariants, per-element round-trips, an AVR core cross-checked against avr-gcc's own encodings, a RISC-V core, an ARMv6-M core checked against arm-none-eabi-as, and end-to-end Arduino, ESP32-C3 and Raspberry Pi Pico firmware tests) and 78 in `circuit-wasm` |
| Front-end `web/` | the reference: loads/edits/simulates/renders, example-circuit menu, visual Demo Gallery (Grid & List modes with lazy offscreen preview thumbnails), edit dialogs (including text/textarea rows), undo/redo, scopes (time domain, FFT spectrum, X-Y, stack/unstack/combine/separate), sidebar measurement panel, serial console, full Microcontrollers Draw menu, `?ctz=`/`?cct=`/`?startCircuit=`/`?editable=` links, i18n (en + zh-Hans) |
| Front-end `web-next/` | the modern one: everything above, plus a docked chart panel (time domain, spectrum, X-Y, crosshair), a measurement panel, a searchable element palette, a visual Demo Gallery (Grid & List view modes, category sidebar, live rendered preview thumbnails), a right-click menu, a command palette and a shortcut sheet, and a background grid on the circuit canvas. UI in four languages (en/zh/fr/ru, switch in the top bar or `?lang=`, remembered in localStorage); all bundled example circuits carry Chinese menu names and a one-line description shown in the Inspector and Demo Gallery (`src/lib/circuit-zh.ts`); other languages fall back to the English names |
| macOS front-end | **not built.** The core exports everything it needs (see `ARCHITECTURE.md`); the design decision that made this cheap was to put the pan/zoom/hit-test/render layer *in the core* rather than in each GUI. |

### Verified end to end

Both front-ends' smoke tests drive the real wasm build in a real browser and assert
behaviour rather than pixels. `web/`'s: an example circuit loads from the served
directory, the divider in `voltdivide.txt` reads 5 V / 7.5 V / 2.5 V at its taps,
editing a resistor to `2k2` moves a node to 3.125 V, a `?ctz=` deep link round-trips
through LZString, a circuit with an `o` line reports a scope whose plot buffer holds
635 distinct sample values against the 2-3 Hz sine it is watching, and the scope
settings panel's checkbox reaches the core as a flag bit.

`web-next/`'s adds what that panel made possible: the spectrum drawn for a 40 Hz
source peaks at 39.7 Hz (one bin of the ring's resolution), the X-Y view accumulates
a locus on both axes, the crosshair's time agrees with the simulation clock, and the
measurement panel's row is the core's own text character for character. Run either
`node scripts/smoke.mjs` for the current list.

## Fidelity to the original

The port reproduces the original's *behaviour*, including the parts that are
surprising, because the file format and the numerical results depend on them:

- **Node identity is geometric.** Two element posts are the same electrical node
  exactly when their integer coordinates are equal. There is no node table in the
  file format.
- **Node numbering follows element order.** Reordering element lines can change
  which node becomes the reference and therefore the results; `make_node_list`
  keeps the original's order deliberately.
- **Matrix simplification.** Rows with a single non-constant entry are eliminated
  and their value becomes a constant, with later stamps folded into the right-hand
  side. The `RowInfo` indirection is reproduced rather than replaced by a solver
  from a crate, because the elimination order affects the last bits of the result
  and hence nonlinear convergence.
- **Crout LU with the original's pivoting.** Partial pivoting uses `>=`, so ties
  select the *last* candidate row; a zero pivot is replaced with `1e-18` instead of
  failing.
- **The convergence protocol** is a single boolean that elements clear, plus
  per-element Newton limiting and gmin stepping — not a residual norm.
- **Grid snapping has a half-cell bias downwards** (`(x + size/2 - 1) & ~(size-1)`),
  so with a 16-unit grid the first coordinate that rounds up is 9, not 8.
- **Wires are removed from the matrix** and their currents computed by a separate
  propagation pass.

Where the port *diverges*, it is deliberate and documented at the site:

- **Deterministic iteration.** The original used an unseeded `java.util.Random` and
  `HashMap` iteration order in a few places; the port seeds its
  `java.util.Random`-compatible LCG and uses ordered maps, so a circuit replays
  identically. The RNG reproduces Java's stream exactly for a given seed, including
  the `Math.abs(Integer.MIN_VALUE)` overflow quirk in `getrand`.
- **Resizing keeps parts well-formed.** The original's handle drag (`movePoint`)
  let a part that may not be diagonal (an op-amp, a transistor) be skewed, with its
  pins stranded off the grid, and let an SCR or a triac collapse to zero length
  and draw out to the origin. The port keeps such parts horizontal or vertical
  while resizing, refuses any shape that would leave a part without size, and
  offers no resize handles on parts drawn at a fixed size (chips, boards,
  displays). Placing or resizing a transformer keeps its winding gap no taller
  than the part is long (a taller gap squeezes both coils into one line), and a
  transmission line dragged out straight gets two grid squares of rail
  separation instead of one. Loaded files keep their shapes. See
  `docs/DEVIATIONS.md`.
- **No wall-clock in the simulation.** `runCircuit`'s frame pacing moved out to the
  caller, so results do not depend on host timing. `ProbeElm`/`TestPointElm` measure
  with simulation time, not `System.currentTimeMillis()`.
- **The audio elements** model the signal path faithfully (sample buffers, the
  exact integer stream the original handed to Web Audio) but do not touch an audio
  device. The core never blocks on I/O.
- **Composite internal nodes** are ordered by insertion rather than by `HashMap`
  iteration, so subcircuit node numbering is reproducible.
- **The X-Y (Lissajous) trace is a ring buffer, not a bitmap.** The original
  painted each sample into an offscreen image and faded it a little every frame,
  so the trace's length depended on the fade rate and the frame rate. A headless
  core has no canvas to keep or fade, so `Scope` keeps the last `XY_CAPACITY`
  (8192) `(x, y)` pairs and a UI draws them all — the same trace, with a bounded
  and reproducible length, cleared on the same events (`Scope::xy_clear`).

The one **addition** with no Java counterpart is the **Arduino Uno**
(`elm/arduino.rs` + `avr/`), built on the datasheet rather than on a port:

- **It is a fifth element family, not a `ChipElm`.** `ElmKind::ArduinoUno`
  hangs off `CircuitElm`, so none of the 74-series chip special cases (clocks,
  fixed pin configurations) apply to it. Its `23` programmable pins reuse the
  chip family's *tri-state* pattern instead: one voltage source per pin into an
  internal node, switched between a 1 Ω drive, a 40 kΩ pull-up (PORT bit set on
  an input), and a 1e8 Ω release, so writing `DDRx` mid-run never changes the
  matrix topology.
- **An Arduino Nano** (`245`) is the same element with the Nano's headers (a
  `Board` description): thirty pins, the analog-only A6 and A7 on ADC
  channels 6 and 7, and its two RESET pins tied together.
- **The firmware travels inside the circuit file.** `Avr::parse_hex` consumes
  the Intel HEX the Arduino toolchain emits and the element dumps the raw
  program bytes as one base64 token — the same single-token carrier as
  `CustomLogicModel`'s escaped program — so save/load, undo, clipboard and
  `?ctz=` deep links carry the sketch without a second file channel. The
  alphabet is URL-safe (`-`/`_`) because the file tokenizer splits on `+`.
- **Time is simulation time, so firmware runs in slow motion.** `cycles_per_step`
  cycles execute per accepted timestep (default 80 ≈ 16 MHz at the default
  5 µs step, and it is an editable field), rather than the core chasing the
  host's wall clock. The solver advances ~1000× slower than real time, so a
  `delay(1000)` sketch takes many real seconds; firmware-centric circuits
  should raise `max_time_step` or `cycles_per_step`. This keeps results
  reproducible and independent of the host frame rate, exactly like the rest
  of the port.
- **The peripherals real sketches use are modelled**: the three
  timer/counters and their interrupts (`millis()`/`delay()`/
  `analogWrite()`/`tone()`), the ADC (`analogRead()`, temperature channel
  included), the external and pin-change interrupts (`attachInterrupt()`),
  Timer1's input capture, a kilobyte of EEPROM with the chip's write timing,
  USART0 (the `Serial` console, both directions), SPI, and the TWI master
  (`Wire`). Nine sketches compiled by the real `arduino-cli` toolchain are
  part of the test suite, each asserting hand-derived timing or bit patterns —
  a blinking LED, an analog threshold, an interrupt counter, an EEPROM
  round-trip, a serial greeting plus echo, an SPI loopback, a pulse width
  through input capture, a TWI probe, and the `LiquidCrystal_I2C` library
  driving the I²C LCD. Five more sketches ship as *examples* rather than tests
  (`assets/arduino/`, built into the Circuits menu by
  `scripts/build-arduino-examples.mjs`: an LED chaser, a button, a serial
  echo, an I²C LCD counting its uptime, and an I²C LCD showing what is typed
  into the serial console, cleared by a push button), so a reader can open a working
  sketch from the menu instead of uploading firmware first. The 2.5 V logic threshold is the simulator's, not
  the datasheet's `V_IH`/`V_IL`.
- **Pins that change between timesteps are not lost.** The board meets the
  solver once a step, which on a firmware-centric board is thousands of CPU
  cycles, so a `shiftOut` clock or a servo pulse would be over before the circuit
  looked. The core logs every change to what its ports present with the CPU
  cycle it happened on (`avr/pins.rs`), and the board hands each pin's changes
  to any element wired straight to it that asks (`pin_trace.rs`) — the channel
  a parallel LCD, a 74HC595 or a servo needs. Building it found an ALU bug:
  AND/OR/EOR cleared the carry, which avr-gcc relies on, so every bit `shiftOut`
  sent was 0.
- **Parts can answer the firmware inside a timestep.** An HC-SR04's echo
  starts a few hundred microseconds after the trigger and `pulseIn` times it
  to the microsecond. A part like that offers a model of its pins
  (`pin_device.rs`), and the board runs its core against it: the core stops
  after any instruction that changes a pin the part is on, or on the cycle the
  part has a change of its own due, and the answer is in the input register
  before the next instruction. Firmware therefore runs after every element has
  taken the step in (`Elm::run_firmware`).
- **Neither bus invents a far end.** SPI's shift register is looped back to itself, so
  `SPI.transfer(x)` returns `x` — the MOSI-to-MISO jumper of a bench loopback
  — while the divider table, the write-collision flag and the
  read-the-status-then-the-data sequence that clears the completion flag are
  all the chip's; nothing on the MISO pin can change what a transfer receives,
  and at any workable timestep its level would be stale anyway (a byte at the
  default divider is 32 cycles against a 5 µs step). TWI is master-only, and
  what answers it is whatever is really wired to A4/A5 (the I²C display below,
  through `i2c.rs`); with nothing there every address byte is answered with a
  NACK, so `TWSR` reports `0x20` (SLA+W) or `0x48` (SLA+R) and
  `Wire.endTransmission()` returns its "received NACK on transmit of address"
  status, `2` — which is what firmware sees when the chip it wants is
  missing. `SPM` is a no-op, so a bootloader, or a sketch that writes its own
  flash, is the one thing this element cannot run.
- **Boards talk to each other over serial.** With the transmitter on, D1
  carries the real frames bit by bit (start bit, data LSB first, stop bit);
  the bytes themselves travel on a byte-level line (`uart.rs`) keyed by the
  node D1 sits on, and a board whose D0 is on that node — another Uno, or an
  ESP32-C3's `Serial1` RX pad, or a Pico's UART RX pin — receives them if
  its baud rate is within 5%.
  Otherwise the receiver counts framing errors in its info panel.

The second addition is the **16×2 I²C character LCD** (`elm/display.rs`), the
module sold everywhere as "LCD 1602 I2C": a PCF8574 backpack in front of an
HD44780, driven by the `LiquidCrystal_I2C` library. It reaches the Uno over a
transaction-level I²C bus (`i2c.rs`) rather than over SDA and SCL:

- **The wires cannot carry I²C here, so the protocol moves up a level.** The
  Uno runs its core once per accepted timestep and its TWI drives no pins at
  all; one SCL period at the Arduino core's 100 kHz is 160 CPU cycles — two
  timesteps — and a byte is nine of those. Instead, a slave registers itself
  each timestep against the *nodes* its SDA and SCL posts sit on, a master
  takes a snapshot of its own node pair before it runs, and what it put on the
  wire comes back as a list of events the bus routes to whoever was addressed.
  **Wiring still decides everything**: a module not wired to A4/A5 is on a
  different node pair and is as invisible as an absent chip, and the address it
  answers to is what produces an ACK. What is given up is the electrical layer —
  no bus capacitance, no clock stretching, no arbitration, no bit timing.
- **The controller is the datasheet's**, modelled on its own so a
  parallel-wired panel can reuse it: 80 bytes of DDRAM split at 0x40 (so text
  past column 16 goes off-screen, exactly as it does on the bench), CGRAM for
  eight custom characters, the four-bit interface and the initialisation
  sequence that switches it, entry mode, display shift, and the A00 character
  ROM drawn to its 5×8 cells — ¥ at 0x5C and arrows at 0x7E/0x7F included. The
  busy flag is not modelled: the libraries delay instead of polling it.
- **It needs its supply and its address.** Below 3 V the panel stays dark
  rather than quietly working, and the backpack's address is an edit-dialog
  choice between the PCF8574's 0x27 and the PCF8574A's 0x3F — the two magic
  numbers every sketch carries one of, and the usual reason a real one shows
  nothing.
- **The 20×4 module is the same element with bigger glass** (dump type `219`).
  The controller still has two 40-character lines; the panel's lines three and
  four are their far halves, which is why `setCursor(0, 2)` is address 0x14
  and why text running off line one carries on in line three.
- **An SSD1306 OLED module** (`elm/oled.rs`, `235`) sits on the same bus at
  0x3C or 0x3D, 128×64 or 128×32 as its edit dialog says. It takes the
  control byte (Co and D/C#), the command set Adafruit_SSD1306 uses (charge
  pump, horizontal/vertical/page addressing with column and page windows,
  display on/off, contrast, invert, entire display on, segment remap, COM
  scan direction, start line, offset, multiplex) and draws GDDRAM on the
  glass, two units a pixel. The Adafruit library draws into it unchanged;
  scrolling and the COM pin wiring are not modelled.
- **A Grove SH1107 128×128 OLED module** (`elm/oled.rs`, `261`) sits on the
  same I²C bus at 0x3C or 0x3D with 16 pages × 128 columns of GDDRAM (2048 B),
  single-byte page (`20h`) and vertical (`21h`) addressing commands, two-byte
  7-bit start line (`DCh`) and display offset (`D3h`), and built-in DC-DC
  control (`ADh`, enabled on reset).

Two LED parts sit beside it for the same line of sketches (`elm/leds.rs`): an
**RGB LED** (`220`, legs R/COM/G/B, common cathode or common anode) and a
**10-segment LED bar graph** (`221`, each segment its own anode and cathode, in
five colours or green-yellow-red), and a **4-digit seven-segment display**
(`239`, segment lines A..G and DP shared by the four digits, one common pin
per digit, common cathode or common anode) for sketches that multiplex the
digits themselves. Every channel is an ordinary LED junction.
Unlike `LEDElm`, which shows the last timestep's current, they show each
channel's current averaged over the timesteps since the previous frame, so an
`analogWrite` channel glows dimmer instead of flickering. The original's
**push switch** (`PushSwitchElm`, a momentary `s` line) is in both front-ends'
Draw menus; it closes while the mouse holds it and springs back on release.

Several parts read pins faster than a timestep, through the pin traces described
above: a **74HC595** (`elm/shift.rs`, `222`) that `shiftOut` fills and that
traces its own serial output so a chain of them works in any placement order,
a **servo** (`elm/servo.rs`, `223`) that times each pulse to the CPU cycle and
maps it with the Servo library's 544–2400 µs defaults, **parallel LCD
16×2/20×4 modules** (`224`/`225`) that latch the data lines on E's falling edge,
a strobe of about a microsecond, in 4-bit or 8-bit wiring, and a **bipolar
stepper motor** with an **A4988 driver** (`elm/stepper.rs`, `226`/`227`). The
motor turns half a step at a time by the order its coils are energised in, as
Wokwi's does, so it can be wired straight to four pins or to the driver; the
driver counts STEP pulses in full to 1/16 steps and traces its outputs for the
motor. Driven by anything other than a board they read their pins as voltages,
as any other part does.

An **HC-SR04 ultrasonic sensor** (`elm/sensors.rs`, `228`) answers a 10 µs
trigger with an echo 58 µs wide per centimetre, at a distance set in its edit
dialog; a sketch's `pulseIn` reads it inside the same timestep. A **74HC165**
(`elm/shift.rs`, `229`) loads its eight inputs on PL and moves the next one
into Q7 on each clock edge, where the sketch's next `digitalRead` finds it; a
chain of them passes bits along Q7-to-DS inside the run, taking each
neighbour's bit from before the shared clock edge, in any placement order. A
**DHT22** (`elm/sensors.rs`, `230`) answers a start signal on its open-drain
data line with the datasheet's forty-bit frame, which a sketch timing each
bit with counted `digitalRead` loops, as the Adafruit library does, decodes.
A **DS18B20** module (`elm/sensors.rs`, `234`) speaks 1-Wire on DQ with its
own 4.7 kΩ pull-up: reset and presence, READ/SKIP/MATCH ROM, SEARCH ROM and
ALARM SEARCH (several on one bus are told apart by the serial number in the
edit dialog), CONVERT T with a conversion time that follows the resolution,
the scratchpad with its CRC, and the EEPROM copy of TH, TL and the
configuration, which is saved with the circuit. The OneWire and
DallasTemperature libraries find and read it unchanged. A **TM1637 4-digit
display** (`elm/ledmodules.rs`, `236`) takes its two-wire frames on CLK and
DIO with the module's own pull-ups, acknowledges each byte by pulling DIO
low on the ninth clock inside the run, and shows the four digits and the
clock colon at the pulse width display control sets; TM1637Display drives
it unchanged. A **MAX7219 8×8 LED matrix** (`elm/ledmodules.rs`, `237`) and **MAX7219 8-digit seven-segment display** (`elm/ledmodules.rs`, `260`)
only listen, like the 74HC595: they replay the board's traces of DIN, CS and
CLK into a 16-bit shift register, latch on LOAD, and trace DOUT for the
next module, so LedControl drives a chain of them; digit registers, Code B
decode, intensity, scan limit, shutdown and display test are modelled.
An **HX711 load-cell amplifier** (`elm/hx711.rs`, `248`) comes with its load
cell, whose weight, counts a gram and zero offset are set in its edit
dialog. It pulls DOUT low when a conversion is ready (ten a second, the first
400 ms after power-up), shifts the 24 bits out MSB first on PD_SCK's rising
edges inside the run, takes one to three more pulses as the next gain (A128,
B32, A64), and powers down when PD_SCK stays high over 60 µs. A copy of the
bogde HX711 library's read reads it on the Uno and the ESP32-C3.

A **WS2812 LED strip** (`elm/neopixel.rs`, `232`, 1–64 LEDs) decodes the
board's pin trace on its data line: a high of 0.6 µs or more is a one, each
LED keeps its own 24 bits (green, red, blue) and a low of 50 µs shows the
frame. The Adafruit NeoPixel library drives it from the Uno (cycle-counted
assembly) and from the ESP32-C3 (the RMT peripheral); the ESP32-C3 board's
own RGB LED uses the same decoder.

Three parts are worked by clicking on them, which is not an edit: a **4×4
keypad** (`elm/inputs.rs`, `243`), whose pressed key joins its row to its
column — a scanning sketch that drives a column low and reads the rows at
once hears it inside the same run — a **KY-040 rotary encoder** (`244`),
turned a detent by a click on either half of the knob and pushed by a click
in the middle, whose quadrature edges come 2 ms apart on the board's clock,
and an **IR receiver with its remote** (`elm/infrared.rs`, `249`): a click on
one of the remote's 21 keys sends an NEC frame (and a repeat code every
108 ms while held), which the receiver's active-low OUT passes on with its
edges on the board's clock.

Two I²C devices have a register file (`elm/i2c_sensors.rs`): a **DS3231
real-time clock** (`246`), whose time is a start set in its dialog plus the
simulation's time until a sketch writes it, and an **MPU-6050** (`247`),
which reports the acceleration, rotation and temperature set in its dialog
in the range the sketch picked. Each hands the bus a copy of its device
model (`crate::i2c::I2cTarget`), which the board's run drives as it goes,
so writing a register number — or waking the sensor — and reading straight
after is answered as the chip would. A **BMP280** (`251`) works the same
way: chip id, soft reset, the datasheet example's trimming parameters,
forced and normal mode with the typical conversion time on the simulation's
clock, and raw readings worked back from the temperature and pressure in
its dialog so that the datasheet's own 32-bit compensation formulas give
those values again. A **BH1750 light sensor** (`252`) has no registers: its
model takes each byte written as an opcode (power, reset, the continuous
and one-time H, H2 and L modes, MTreg) and a read returns the count, lux ×
1.2 × MTreg / 69, after the typical measurement time.

The second board is an **ESP32-C3-DevKitM-1** (`elm/esp32c3.rs`, `231`), which
runs the same `.bin` that `arduino-cli compile -b esp32:esp32:esp32c3` writes
(Arduino-ESP32 3.3.11, ESP-IDF 5.5.5) — FreeRTOS, the ESP-IDF drivers and all —
on an RV32IMC core (`rv32/`) inside a model of the chip (`esp32c3/`). The
implementation notes are in `docs/ESP32.md`; the choices a reader can see are:

- **The mask ROM is carried out natively, not loaded.** No Espressif ROM file is
  needed. Each ROM function ESP-IDF calls is implemented by address in
  `esp32c3/rom.rs` (136 entries: `printf`, delays, the interrupt matrix, MD5,
  CRC32, the analog I²C registers, newlib string helpers, `qsort` calling back
  into the firmware, and every libgcc integer and floating-point helper); an
  address that has no implementation halts the chip and names itself.
- **The boot is direct.** Instead of the ROM loader and the second-stage
  bootloader, the model reads the partition table, checks the application
  image, maps its flash segments through the MMU, copies its RAM segments and
  starts at the entry point with the ROM variables the application reads
  already filled in. So `millis()` starts earlier than on a bench board.
- **Time is ticks of the 160 MHz clock**, one per instruction, and every
  peripheral reports its next event; `wfi` jumps straight to it, so a sketch
  sitting in `delay()` costs almost no host time. The default 800 ticks per
  timestep is real time at the default 5 µs step. The CPU runs at 160 MHz
  whatever its clock registers say; only the cycle counter follows them, so
  ESP-IDF's rescaling of it when it leaves the bootloader's 80 MHz comes out
  right.
- **The peripherals the Arduino API reaches are modelled from the register
  headers**: the system timer (the FreeRTOS tick), both timer groups with their
  watchdogs, the RTC controller, the interrupt matrix, both UARTs (UART0 is the
  console), the USB Serial/JTAG serial port with a host on it, the SPI flash
  controller and a flash chip (so `Preferences`/NVS
  survives a power cycle), GPIO with the matrix and IO MUX, the one-shot ADC,
  LEDC (`analogWrite`, `ledcFade`, edge-exact PWM), the RMT transmitter, the
  I²C master (`Wire`, on the same transaction-level bus as the Uno, so the I²C
  LCD works with it), the GPSPI2 master (`SPI`: SCK, MOSI and CS reach the
  pins edge by edge and MISO is sampled on the wire, so a 74HC595 or 74HC165
  chain works on hardware SPI; a MOSI-to-MISO jumper loops back), and factory eFuses including an ADC calibration
  consistent with the model's ADC. Nine sketches compiled by `arduino-cli`
  are end-to-end tests: a blink with its uptime, inputs with an interrupt,
  serial echo and an NVS boot counter, analog in and out with a hardware fade,
  a `Wire` bus scan that prints "Hi" on an LCD1602 I²C wired to IO8/IO9,
  `LED_BUILTIN`, restarts and a panic, both watchdogs, the cycle counter
  against the system timer, and `Serial` on USB with "USB CDC On Boot".
- **The board's RGB LED is drawn.** The Arduino core's ESP32-C3 variant makes
  `LED_BUILTIN` the on-board WS2812 on GPIO8, so even the stock Blink example
  goes through RMT. The board decodes GPIO8's own pulses with the WS2812B's
  timing and paints the colour it latched.
- **One example ships in the Circuits menu** (`ESP32` group,
  `assets/esp32/`, built by `scripts/build-esp32-examples.mjs`): a push button
  toggles an LED and counts on an I²C LCD while the RGB LED changes colour, so
  the board can be tried without the ESP32 toolchain. Its LCD is on IO7/IO6,
  not the core's default IO8/IO9: GPIO8 is the RGB LED, and driving the LED
  takes the pin away from the bus, on the bench as here.
- **The serial console follows the sketch's `Serial`.** It is UART0, which
  the DevKitM-1's USB connector reaches through its USB-to-UART bridge, until
  a sketch opens `Serial` on the chip's own USB Serial/JTAG port — what a
  build with "USB CDC On Boot" does, the default for boards such as
  XIAO_ESP32C3 and the ESP32C3 Super Mini — and from then on it is that port,
  with a USB host attached. A real DevKitM-1 shows nothing from such a build.
- **An ESP32-C3 Super Mini** (`233`) is the same chip on a smaller board:
  eight pins a side, no RST pin, and a blue LED on GPIO8 that lights when
  the pin is low in place of the RGB LED. Both boards are one element with a
  different board description (`Board` in `elm/esp32c3.rs`).
- **Not modelled**: Wi-Fi and Bluetooth (no radio, PHY or stack ROM functions),
  SPI DMA and slave mode, RMT receive, I2S, TWAI, the crypto accelerators and sleep modes. The ADC has no noise or offset: it is a
  straight line bent by the non-linearity ESP-IDF's calibration corrects for
  on this chip, so `analogReadMilliVolts` gives back the pad voltage to within
  ESP-IDF's rounding (−3.3 to +1.5 mV), up to 2453 mV at 12 dB.

The third board is a **Raspberry Pi Pico** (`elm/pico.rs`, `240`), which runs
the `.uf2` (or `.bin`) that `arduino-cli compile -b rp2040:rp2040:rpipico`
writes (arduino-pico 6.1.0, pico-sdk 2.x) on a Cortex-M0+ core (`armv6m/`)
inside a model of the RP2040 (`rp2040/`). The implementation notes are in
`docs/PICO.md`; the choices a reader can see are:

- **The bootrom is Rust, not Raspberry Pi's binary.** The ROM image the
  firmware looks functions up in holds trap addresses; the memory, bit and
  flash functions and the 32-entry float and double tables run natively.
  Arithmetic and square root are bit-exact IEEE 754; sine, exponential and
  the rest use fdlibm's algorithms, the same on every platform, so their last
  bit can differ from the chip's.
- **The boot is real from boot2 on.** The model checks boot2's CRC, runs it
  from SRAM as the bootrom does, and from there the SDK's own start-up raises
  the clocks: time is `clk_sys` cycles, converted exactly as the firmware
  moves from the 6.5 MHz ring oscillator to 125 and then 200 MHz, and pin
  changes are stamped in nanoseconds so traces stay comparable across that.
  The default 5 µs of firmware per timestep is real time at the default step.
- **The peripherals the Arduino API reaches are modelled from the pico-sdk
  register headers**: resets, clocks and PLLs, the watchdog, SIO with the
  hardware divider, GPIO and pads, TIMER, both UARTs, the ADC, PWM, both I²C
  masters (on the same transaction-level bus as the other boards), both SPI
  masters, both PIO blocks (so `Servo`, `tone` and NeoPixel work, with
  edge-exact timing) and the USB controller with a host that enumerates it and
  opens its CDC port, so the default `Serial` reaches the console. Twelve
  sketches compiled by `arduino-cli` are end-to-end tests.
- **One example ships in the Circuits menu** (`Raspberry Pi Pico` group,
  `assets/pico/`, built by `scripts/build-pico-examples.mjs`): a push button
  toggles an LED and counts on an I²C LCD, which also shows a potentiometer
  read with `analogRead`.
- **Not modelled**: core1 (`setup1`/`loop1`), DMA, the RTC, I²C and SPI slave
  modes, the Pico W's radio and the RP2350. The ADC is ideal and the
  temperature sensor reads 27 °C.

## Layout

| Path | Contents |
|---|---|
| `crates/circuit-core/src/geom.rs` | integer `Point`/`Rect`, interpolation |
| `crates/circuit-core/src/draw.rs` | the display list — how elements draw without a canvas |
| `crates/circuit-core/src/editor.rs` | view transform, hit-testing, selection, undo, render, info panel |
| `crates/circuit-core/src/matrix.rs` | dense matrix + the original's LU |
| `crates/circuit-core/src/sim.rs` | node analysis, stamping, the time-stepping loop |
| `crates/circuit-core/src/avr/` | ATmega328P-class core, one file per peripheral: instruction decoder, memory map, interrupt plumbing, timers/USART/SPI/TWI/EEPROM/ADC, Intel HEX, base64 |
| `crates/circuit-core/src/elm/` | the `Elm` trait and every element, in families |
| `crates/circuit-core/src/elm/arduino.rs` | the Arduino Uno: 28 header pins, firmware carrier, GPIO bridge to the solver |
| `crates/circuit-core/src/rv32/` | an RV32IMC + Zicsr hart (machine mode): decoder, compressed instructions, CSRs, traps |
| `crates/circuit-core/src/esp32c3/` | the ESP32-C3 chip, one file per block: memory map and run loop, the ROM functions, boot image and MMU, flash, interrupt matrix, timers, RTC, eFuse, UART, USB Serial/JTAG, GPIO, ADC, LEDC, RMT, I²C |
| `crates/circuit-core/src/elm/esp32c3.rs` | the ESP32-C3-DevKitM-1: 30 header pins, firmware carrier, GPIO/ADC/I²C bridge to the solver, the on-board RGB LED |
| `crates/circuit-core/examples/esp32c3_run.rs` | runs a flash image headless and reports where it stopped and which registers it wanted |
| `crates/circuit-core/src/armv6m/` | a Cortex-M0+ core: Thumb decoder, NVIC, SysTick, exception entry and return |
| `crates/circuit-core/src/rp2040/` | the RP2040 chip, one file per block: memory map and run loop, UF2, the bootrom and its float tables, clocks and resets, SIO, GPIO, TIMER, SSI, UART, ADC, PWM, I²C, SPI, PIO, USB |
| `crates/circuit-core/src/elm/pico.rs` | the Raspberry Pi Pico: 40 header pins, firmware carrier, GPIO/ADC/I²C bridge to the solver, the on-board LED |
| `crates/circuit-core/examples/pico_run.rs` | runs a `.uf2` or `.bin` headless and reports where it stopped and which registers it wanted |
| `crates/circuit-core/src/elm/display.rs` | display modules on the bus: the HD44780 controller, its PCF8574 backpack, the A00 font, and the LCD 16x2/20x4 I2C elements |
| `crates/circuit-core/src/elm/oled.rs` | the SSD1306 OLED module on the bus: controller, GDDRAM and glass |
| `crates/circuit-core/src/elm/leds.rs` | several LEDs in one part: the RGB LED and the LED bar graph |
| `crates/circuit-core/src/i2c.rs` | the transaction-level I²C bus two wired elements talk over |
| `crates/circuit-core/src/parse.rs` | the CircuitJS1 text format |
| `crates/circuit-core/src/models.rs` | named diode/transistor/logic/subcircuit models |
| `crates/circuit-core/src/expr.rs` | the expression evaluator for controlled sources |
| `crates/circuit-core/src/scope.rs` | scope buffers, FFT, statistics |
| `crates/circuit-core/tests/` | the test suite, including the shared harness |
| `assets/arduino/` | the shipped Arduino examples: each sketch, the board it runs in (`board.txt`), and the circuit the generator writes beside them |
| `scripts/build-arduino-examples.mjs` | compiles those sketches and splices the firmware into the board |
| `assets/esp32/`, `scripts/build-esp32-examples.mjs` | the shipped ESP32-C3 example (a button, an LED, an I²C LCD and the on-board RGB LED) and its generator |
| `assets/pico/`, `scripts/build-pico-examples.mjs` | the shipped Raspberry Pi Pico example (a button, an LED, a potentiometer and an I²C LCD) and its generator |
| `scripts/sync-assets.mjs` | copies the reference's circuits *and* the examples into each front-end's `public/`, and builds the menu |
| `web/src/renderer.ts` | Canvas2D replayer for the display list |
| `web/src/serial-console.ts` | the reference front-end's serial console panel |
| `web/src/ui.ts` | menus, sidebar, gestures, status |
| `web/src/dialogs.ts` | edit dialogs generated from the core's `editRows()` |
| `web/src/scopes.ts` | scope-strip layout and trace drawing |
| `web-next/src/lib/session.svelte.ts` | the modern front-end's state: the core handle, the frame loop, read-outs |
| `web-next/src/components/ChartDock.svelte` | the docked chart panel, one card per strip column |
| `web-next/src/components/ScopeChart.svelte` | one scope: time domain, spectrum, X-Y, crosshair |
| `web-next/src/components/ProbePanel.svelte` | every measuring element with its live reading |
| `web-next/src/components/SerialConsole.svelte` | the modern front-end's serial console panel |
| `web-next/src/lib/scopes.ts` | scope read-outs and the drawing maths (no framework) |

See [`ARCHITECTURE.md`](../ARCHITECTURE.md) for why it is shaped this way, what the
second front-end reuses and adds, and what a macOS front-end needs.

## License

GNU General Public License v2.0 or later — the same licence as the original, which
this is a derivative work of. See `COPYING.txt`. CircuitJS1 is
Copyright (C) Paul Falstad and Iain Sharp; the port preserves that attribution in
every file header and in the web UI's footer.

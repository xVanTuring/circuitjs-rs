# Architecture

Why the port is shaped the way it is, and where a new front-end plugs in.

## The problem with the original

`CirSim.java` is ~5,800 lines and is simultaneously the simulator, the editor, the
renderer, the event loop and the menu system. Elements reach all of it through a
`static CirSim sim`, and each element's `draw()` talks directly to a GWT Canvas2D
context. Roughly a third of the file is simulation and two thirds are chrome, with
no seam between them.

Three of the original's assumptions do not survive a naive translation:

1. **A global mutable singleton.** Elements call `sim.stampResistor(...)`. Rust has
   no safe equivalent, and threading a global through `dyn` element objects would
   make the core unusable from more than one thread or instance.
2. **Fields on a class hierarchy.** Traits cannot own fields, so the ~30 fields
   every element shares (`x`, `y`, `points`, `nodes`, `volts`, `current`,
   `boundingBox`, …) have nowhere to live.
3. **`instanceof`.** Used in ~53 places in `CirSim` alone, meaning "is this element,
   or a subclass of it?" — with no type tag to check.

## The three decisions everything else follows from

### 1. Shared state lives in `Base`; the simulator is passed in

Every element embeds a [`Base`](crates/circuit-core/src/elm/mod.rs) and exposes it
through `base()`/`base_mut()`. The `Elm` trait's default methods read it, so an
element implements only what is genuinely its own — the same convenience Java got
from inheritance, without duplicating 30 fields 130 times.

The `static CirSim sim` becomes `&mut State`, passed explicitly to `stamp`,
`do_step`, `calculate_current`, `step_finished`, `start_iteration` and
`set_edit_value`. `State` is exactly the set of globals elements consulted: the
matrix and right-hand side, node voltages, timestep, the convergence flag, the RNG,
and the handful of UI options that affect geometry (the grid size changes pin
coordinates and therefore node identity, so it cannot be treated as presentation).

This is why `Simulator` is split into `elms: Vec<Box<dyn Elm>>` and `st: State`:
the two are borrowed disjointly, so `for e in &mut elms { e.stamp(st) }` compiles
without `Rc<RefCell<..>>` or unsafe.

### 2. `instanceof` becomes a kind table plus `canonical`

[`ElmKind`](crates/circuit-core/src/elm/mod.rs) has a variant per Java class, and
[`parent`](crates/circuit-core/src/elm/mod.rs) records the superclass chain,
transcribed from the Java sources. `is_a(k, target)` walks it.

Two subtleties are worth knowing because both caused real bugs:

- **Some Java classes are both concrete and a superclass.** `VoltageElm`, `RailElm`,
  `DiodeElm`, `MosfetElm`, `JfetElm` and friends have instances *and* subclasses. The
  enum carries two variants for those — the concrete one (`Voltage`) and a `*Elm`
  alias (`VoltageElm`) so the Java question `x instanceof VoltageElm` can be asked.
  [`canonical`](crates/circuit-core/src/elm/mod.rs) collapses the alias, so a chain
  that passes *through* the class still matches: `is_a(Jfet, Mosfet)` is true because
  `JfetElm extends MosfetElm`. Before that was added, `is_a(Rail, RailElm)` was
  false, which broke `set_ground_node`'s rail detection and made **25 bundled
  circuits** stop with "Matrix error".
- **The table is worth testing exhaustively.** `ALL_KINDS` exists so a test can walk
  every variant and assert the chain terminates, is reflexive, and matches a list of
  relationships transcribed from the Java.

### 3. Elements emit a display list; front-ends replay it

Elements do not know about canvases. `draw()` appends resolution-independent
commands to a [`DisplayList`](crates/circuit-core/src/draw.rs) — `Vec<f64>` opcodes
plus a side table of interned strings — which a front-end replays onto whatever
surface it has.

This is the decision that makes a second GUI cheap. The alternative (each GUI draws
its own 130 element shapes) means reimplementing every element's rendering per
platform, and any divergence in a shape or a hit-test rectangle is a divergence in
behaviour. The primitive set is small — line, rect, ellipse, arc, closed polyline,
filled polygon, text, linear gradient, save/restore/transform — because the original
only ever used Canvas2D's basics. There are no Béziers and no image drawing.

The one thing the core needs from the host is **text measurement**, since label
placement depends on real font metrics. That is a `TextMetrics` trait: the browser
passes a JS callback, headless code passes an approximation, AppKit will pass
`NSAttributedString.size()`.

## The view/editor layer

`CirSim`'s mouse handling, selection, hit-testing and undo are not presentation —
they are pure functions of the document. They live in
[`editor.rs`](crates/circuit-core/src/editor.rs) for the same reason as the display
list: two front-ends that compute hit-testing independently will disagree with each
other and with what is drawn. The rubber band itself is drawn too: `editor::render`
takes the editor's `selected_area` and appends it last, in the select colour,
exactly where the original's `CirSim.paintGraph` painted it — so every front-end
shows the marquee without implementing it.

- `View` owns the pan/zoom transform and the circuit↔screen mapping, stored the way
  Canvas2D stores it so the same six numbers go to `setTransform` or
  `CGAffineTransform`. `fit()` reproduces the original's `centreCircuit`, including
  its `scale ≤ 1.5` clamp and its margins.
- `Editor` owns selection, hit-testing (`hit_test`, `post_at`, `switch_at`), the
  mutations (`add_element`, `finish_add`, `move_selected`, `move_post`,
  `split_wire`, `delete_selected`), switch clicks (`press_switch` on mouse-down;
  a push switch stays held until `release_switch` on mouse-up, the original's
  `heldSwitchElm`), presses on parts worked by hand (`press_part` asks each
  element's `Elm::press_at` whether it has a key or knob under the pointer,
  and `release_part` lets it go on mouse-up; neither is an undo step) and
  undo/redo/copy/paste. Undo entries are dump
  strings, which means undo, redo, the clipboard, auto-recovery, save and export all
  share one implementation.

One quirk worth knowing: **hit-testing uses the bounding box the element computed
while drawing**, exactly as the original did, so a front-end must render a frame
before the user can click anything. Elements that have never been drawn fall back to
their `(x,y)`–`(x2,y2)` span.

## The document format is the interface

`read_circuit`/`dump_circuit` are one implementation of the CircuitJS1 text format:
the `$` options line, element lines with their type codes, `o` scopes, `!` custom
logic, `32`/`34` transistor and diode models, `.` subcircuits, `38` sliders and `h`
hints, plus the escape/unescape rules. Because the format is complete:

- save, load, export-as-text, export-as-link (`?ctz=` via LZString), undo, redo, the
  clipboard and auto-recovery are all the same code path;
- the 330 example circuits are the regression corpus — `cargo run --example
  corpus_report` reports what parses, what runs, and what is not ported yet;
- file-format fidelity is testable directly: load → dump → load → dump must be a
  fixed point, and *every* ported type must survive a save/load cycle with its kind
  and its live state intact. Both are tested, and both caught real bugs (a lost
  inductor current affecting 32 circuits; three subclasses writing their parent's
  type code).

## The Arduino Uno: a CPU inside the solver

The reference simulator has no microcontroller, so this is the one part of the
port with no Java source to follow. It is split in two on purpose:

- **`avr/` is a pure ATmega328P core.** A flat `[u8; 0x900]` data space
  (register file, I/O window, SRAM) makes `LD`/`ST`/`IN`/`OUT`/`PUSH`/`POP`
  share one path with no `unsafe`; the decoder is an ordered mask chain in
  datasheet order, with cycle counts from the 328P instruction summary. It has
  no reference to the simulator at all, which is what lets its tests be
  exhaustive (decode, flags, stack, vectors, HEX, base64) and lets the
  encodings be cross-checked against `avr-as`/`avr-objdump`. The module is
  split one file per peripheral (`cpu`, `timers`, `usart`, `spi`, `twi`,
  `eeprom`, `adc`, `interrupts`, `hex`, `base64`); `mod.rs` holds the chip
  itself — the `Avr` state, reset, the data-space dispatch that routes a load
  or store to the peripheral that owns it, and the run loop. Each peripheral
  file keeps its registers, state, clock ticks, interrupt line and tests
  together, and reaches the skeleton through `pub(super)`.
- **`elm/arduino.rs` is the bridge.** One element owns the core and presents
  the 28 header posts to the solver.
- **`i2c.rs` is a third layer, between elements rather than under one.** It is
  where a display module and a board that are *wired together* meet, and
  `elm/display.rs` is its first inhabitant. See below.
- **`pin_trace.rs` is the same kind of layer, for pins instead of a bus.** The
  core logs every change to what its ports present, stamped with the CPU cycle
  (`avr/pins.rs`, hooked into the `DDRx`/`PORTx`/`TCCRnA` stores and the timer
  ticks that move a compare output). After each run the board replays that log
  per pin and publishes a `PinTrace` for every pin whose node an element has
  watched this step; the watcher replays it in `step_finished`. This is what a
  device needs whose signals finish between two timesteps — a parallel LCD's
  enable strobe, `shiftOut` into a 74HC595, a servo's pulse width. Keyed by node,
  like the bus, so wiring decides who hears what, and cleared on analysis,
  because node numbers are handed out again.
- **`uart.rs` is the serial line between boards.** A board posts each byte it
  finishes sending, with its baud rate, on the node its TX pin sits on; a
  board reads the node its RX pin sits on through its own cursor and keeps
  the bytes sent at a baud rate within 5% of its own. Element order does not
  matter: a byte posted after the receiver ran this step is picked up next
  step. The AVR also draws the frames on D1 through its pin log, so what the
  line carries is visible, but reception never decodes voltages.

  The hard part is that element order is arbitrary: `step_finished` runs down
  the list, so a reader can be a step behind one producer and two behind
  another (the second 74HC595 of a chain, placed before the first, placed
  before the board). Three rules keep replay in cycle order regardless.
  Traces are *read* with a per-reader cursor rather than taken, so a clock line
  can have many readers. Producers `announce` in `start_iteration`, which runs
  for every element before any `step_finished`, so a reader knows which inputs
  will be traced even before the first trace arrives. And `LogicInputs` only
  releases edges up to the cycle every traced or announced input has reached,
  holding the rest for a later step — conservative synchronisation, in
  miniature. Labelled nodes, which join two node numbers through a 0 V source,
  `join` them into one group so a trace crosses a label as the voltage does.

  Values that come from a voltage rather than a trace have no cycle stamp, and
  each needs one that fits. A part that republishes (the A4988 between a board
  and a motor) stamps a change it made because of a voltage — its supply coming
  up — where its replay had got to, not at the end of the span, or its trace
  comes out of order. And where a trace says the pin was not driving, a reader
  that got the trace a step late reads the voltage of the step the trace began
  in: this step's voltage already shows the pin as the board left it, and
  reading that into the start of the trace invents an edge.
- **`pin_device.rs` is the other direction: a part that answers inside the
  run.** A trace can arrive a step late because the part only listens. An
  HC-SR04 cannot: `pulseIn` starts timing its echo a few hundred microseconds
  after the trigger, inside the same run. Such a part offers a `PinDevice`, a
  model of what it does at its pins, and the board runs its core against it:
  `Avr::run_attended` stops the core after any instruction that changes a pin
  a device is on (`set_pin_watch`) and at the cycle a device has an output
  change due, hands the device the change with its cycle, and writes what is
  on the wire back into the input register before the next instruction. The
  model stays inside its element, which draws it, saves it and drives its
  outputs into the solver as usual.

  The board sees the circuit as nets (`Wiring`): nodes with one of its pins
  and a device pin, and nodes with two device pins and no board pin, such as
  one 74HC165's Q7 into the next one's DS. A device pin is told what the rest
  of its net does to the wire, never its own output, so an open-drain part
  pulling low does not hear itself. A device's output reaches the others on a
  device-only net when the core next stops, which is always after the
  instruction that caused the change, so a clock shared down a chain reaches
  every part before its neighbour's new bit does.

  That needs the board to reach other elements while it runs, which
  `step_finished` cannot give it. So firmware no longer runs there: the
  simulation calls `Elm::run_firmware` on every board after every element's
  `step_finished`, handing it the `pin_device()` of every other element
  (`split_at_mut` around the board, no shared ownership). A side effect is
  that every trace reader now hears a board a step after the step it ran, in
  whatever order the parts were placed, where before it depended on which
  side of the board a reader sat.

**Why GPIO became a voltage source per pin, through a resistor.** `ChipElm`
builds a *fixed* set of output voltage sources at analysis time, but on an AVR
every pin's direction changes at runtime with `DDRx`. A source count that
changed would invalidate the matrix mid-run, so instead each driven pin keeps
one source into an *internal* node and switches the series resistor that
connects it to the post: 1 Ω when driven, 40 kΩ when a pulled-up input, 1e8 Ω
when released. That is the same trick the port already uses for tri-state
custom logic and SRAM data pins; it keeps the topology constant while the
element reports `non_linear() == true` and re-stamps the changing resistors in
`do_step`.

**Why the CPU runs in `step_finished`, never in `do_step`.** `do_step` is
called once per Newton sub-iteration and must be idempotent given the same
inputs; `step_finished` is called exactly once per accepted timestep. The
element therefore samples the solver's pin voltages and executes
`cycles_per_step` instructions at the step boundary, and only reads the
resulting `PORTx`/`DDRx` bytes in `do_step`. Inputs are sampled through
`Avr::sync_pins`, which deliberately bypasses the "a program store to `PINx`
is ignored" rule that `write_data` enforces — the hardware separates those
two paths too.

**What a front-end provides.** The element is a normal `Elm`; drawing,
hit-testing and the edit dialogs come from the core. Firmware arrives through
`Elm::load_firmware_hex` (Intel HEX, parsed with checksums in the core) and
status is read back with `Elm::firmware_info`. Anything richer — a UART
console, a pin monitor, a "upload sketch" file picker — is presentation and
belongs to the front-end (the same split as `TextMetrics`: the core computes,
the host shows).

**Peripherals and interrupts.** Timer/counters 0, 1 and 2 are modelled —
normal, CTC, fast PWM and phase correct, with the prescaler, all three possible
TOP sources (0xFF, OCRnA, ICR1) and the compare pins (D5, D6, D9, D10, D11,
D3) — which is the part real sketches actually use: `millis()`, `micros()` and
`delay()` are built on the Timer0 overflow interrupt, and `analogWrite()` and
`tone()` on the compare units. The interrupt path is level-based, as on the
chip: a peripheral asserts `flag && enable`, the core takes the lowest vector
number, and entering the vector clears the flag that raised it. Pins are read
through `Avr::pin_level`, which folds a compare output into the port latch, so
a sketch's PWM reaches the circuit as a square wave instead of being lost
behind `PORTx`.

**The rest of the chip, and what it cost.** Around that core sit the
peripherals a sketch reaches for: the ADC (channel and reference selection,
the 13-clock conversion the core's `while (bit_is_set(ADCSRA, ADSC));` waits
out, `ADLAR`, the write-one-to-clear flag, and the on-chip temperature
channel), the external and pin-change interrupts (edge detection happens where
the element samples the pins, so a `sync_pins` call is what raises
`INTFn`/`PCIFn`; a low-level `ISCn` request is a level, not a flag, and cannot
be dismissed), Timer1's input capture hanging off that same edge detection,
1 KiB of EEPROM with the datasheet's erase-and-write time and the
`EEMPE`→`EEPE` window that guards it, USART0 — a two-deep transmitter, ten
bits a frame at `16 * (UBRR0 + 1)` cycles, and a receive queue the host
fills — SPI, and the TWI master.

Two of those sit between a CPU and a bus whose far end is a device this model
does not have, and both resolve it the same way: by not inventing one. SPI's
shift register is looped back to itself, so the byte `SPI.transfer()` receives
is the byte it sent — the MOSI-to-MISO jumper of a bench loopback — while the
divider, the collision flag and the status-sequenced completion the library
busy-waits on are all real. A TWI address byte is answered only by something
actually wired to A4/A5 (next section); with nothing there it gets a NACK,
which is exactly what `Wire.endTransmission()` reports when the chip it wants
is missing. Both are recorded in the README's deviation list next to the rest.

**How two elements talk when the matrix cannot carry it.** A display module on
the I²C bus is the first case in the port of one element needing to reach
another by protocol rather than by voltage, and the wires genuinely cannot do
it: the Uno's core runs once per accepted timestep, its TWI drives no pins, and
one SCL period at 100 kHz is two timesteps. `i2c.rs` therefore puts an
`I2cBus` on `State` — the one object every element gets a mutable reference to
— and splits the meeting into three steps that fall out of the loop's own
order. A slave `attach`es itself in `start_iteration`, keyed by the **nodes**
its two posts sit on; a master `snapshot`s its own node pair in
`step_finished`, which is after every `start_iteration` and is the whole of
what its core sees of the circuit; and the events the core produced go back
through `deliver`, which routes them to whoever each transaction addressed.

Three properties are worth keeping if this grows a second bus (SPI slaves, a
one-wire sensor):

1. **Wiring still decides who hears whom.** The key is a node pair, so an
   unwired module is on a different bus and NACKs exactly as an absent chip
   does. Nothing is looked up by element index or by name.
2. **The core stays free of the solver.** `Avr` receives a snapshot and hands
   back a list of events; it never learns that nodes or elements exist, which
   is what keeps `avr/`'s tests exhaustive and its API unchanged — adding the
   bus did not touch `run`, `step` or `tick_peripherals`.
3. **A transaction outlives a timestep.** A byte is eighteen timesteps of bus,
   so "who is addressed" lives on the bus, not in a local of `deliver`. That
   was a real bug, and `docs/PITFALLS.md` keeps it.

`elm/display.rs` is the slave side: the HD44780 controller modelled on its own
(so a parallel-wired panel can reuse it), the PCF8574 backpack that turns each
I²C byte into a port state and latches nibbles on E's falling edge, and the
element that owns both and draws the glass. The 16×2 and 20×4 modules are one
element parameterised by an `LcdPanel` (columns, lines, dump type, kind): they
differ only in glass, and the controller maps a four-line panel onto its two
40-character lines itself. `elm/oled.rs` is the second slave, an SSD1306
OLED module, built the same way: a controller struct fed the bus events,
GDDRAM, and a glass drawn as runs of lit pixels.

A display's memory is what tests want to check a sketch against, and `dyn
Elm` cannot be downcast, so `Elm::display_memory` hands it out as bytes (the
OLED's GDDRAM followed by the panel as shown); elements that are not display
modules keep the default `None`.

`elm/leds.rs` holds parts that put several LED junctions in one package (the
RGB LED, the LED bar graph). They reuse `semiconductor::Diode` per channel, as
`SevenSegElm` does, and add one rule a single `LEDElm` never needed: brightness
is the channel's current averaged over the timesteps since the last frame,
closed out in `draw`. `draw` is the only place that knows where a frame ends,
and a frame with no timesteps behind it keeps the previous average, so pausing
does not turn the LEDs off.

**What a front-end provides.** Firmware arrives through
`Elm::load_firmware_hex`, and a sketch's console is a drain-and-feed pair —
`take_serial`/`serial_input` on the element, `takeArduinoSerial`/
`arduinoSerialInput` through the binding. Both front-ends build their panel
from exactly those calls (`web-next`'s in its dock, `web/`'s as a bar under the
canvas), which is the same split as `TextMetrics`: the core carries the bytes,
the host decides what to do with them, and neither panel needs anything the
other does not. On the core side the only unmodelled peripheral a sketch can
reach is EEPROM self-programming (`SPM` is a no-op, and only a bootloader would
miss it).

## The ESP32-C3: a system on a chip behind the same seam

The second board keeps the Uno's split — a core that knows nothing of the
solver, and one element that bridges it — but the core is three layers, not
one, because the chip is:

- **`rv32/` is only the instruction set.** `Hart` holds the registers, the pc
  and the machine-mode CSRs, and `step` executes one instruction against a
  `Bus` trait: `read`/`write`/`fetch16` for memory, and two optional hooks that
  let the owner of the bus take over a CSR (the ESP32-C3's performance counter
  lives in the chip, not the hart). Compressed instructions are expanded to
  their 32-bit equivalents and run through the same decoder, so there is one
  execution path to test. Nothing in `rv32/` knows it is an ESP32-C3; its tests
  run on a 64 KiB RAM bus.
- **`esp32c3/` is the chip.** `SocBus` implements `Bus`: SRAM seen from both
  buses, the flash windows through the MMU, the ROM's data, and the peripheral
  window, where a register address is dispatched to the block that owns it,
  one file per block, each with its registers, reset values (from the ESP-IDF
  register headers), timing and tests. `Esp32c3` owns the hart and the bus and
  runs the loop.
- **The ROM is code in `esp32c3/rom.rs`, not an image.** When the pc enters the
  ROM window, the run loop calls the Rust function for that address instead of
  fetching, and returns to `ra`. A function that needs the firmware — `qsort`'s
  comparator — runs it through `call_guest`, which saves the hart, sets `ra` to
  an address no ROM function occupies, and steps until the pc lands there.

**Time is discrete and event-driven.** A tick is one period of the 160 MHz
clock and every instruction costs one. Each timed block — the system timer,
the timer groups, the UARTs, LEDC, the I²C controller — computes its state
from the current tick rather than being clocked, and reports the tick of its
next event; `SocBus::service` brings them all up to date, raises or drops the
interrupt sources, and records the earliest next event. The run loop services
when the clock reaches that tick, and when the hart is in `wfi` it jumps
straight there. That is what makes an idle FreeRTOS system cheap, and it is
also why PWM edges and I²C completions land on exact ticks: nothing polls.
The CPU clock registers do not change the tick. The one thing that reads them
is Espressif's cycle counter, which counts at the frequency they select,
because ESP-IDF rescales the count whenever it changes that frequency.

**Reset rebuilds the bus.** A watchdog or `esp_restart` constructs a fresh
`SocBus` and moves across only what outlives a reset on the board: the flash
and the flash chip, RTC memory and the RTC `STORE` registers, the console
(including the bytes UART0 still had queued, which the CPU reset ESP-IDF
restarts with leaves the UART to send), the USB host's side of USB
Serial/JTAG (what it has still to take and to send, and whether the program
had made the port its serial console), and everything that belongs to the
circuit rather than the chip (pad voltages, the I²C snapshot and traffic not
yet delivered).

**The console is whichever serial port the sketch uses.** UART0 by default;
once the program enables USB Serial/JTAG's receive interrupt, which only a
serial driver such as Arduino's `HWCDC` does, the console is that port.
ESP-IDF writes its own log to both, so the other port's bytes are dropped
rather than merged. Anything not moved is back at its reset value, which is the
easiest way to be sure a peripheral's reset state matches its header.

**The element is the Uno's again.** `elm/esp32c3.rs` presents 30 header posts;
GPIO pads get a voltage source into an internal node behind a switched
resistor (1 Ω driven, 45 kΩ pulled, 1e8 Ω released). In `step_finished` it
presents the logic levels and the ADC voltages, hands the I²C controller a
snapshot of what is wired to the pads the GPIO matrix routes SDA and SCL to,
runs `ticks_per_step` ticks, delivers the bus traffic, and publishes pin
traces from the chip's tick-stamped pad log — the same three shared layers
(`i2c.rs`, `pin_trace.rs`, the serial drain) the Uno uses, so every I²C slave
and trace reader works with either board. Firmware arrives as a `.bin`
(`Elm::load_firmware_bin`, `uploadFirmwareBin` through the binding) and
travels in the circuit file as a packed, base64 flash image.

## The Raspberry Pi Pico: the same three layers on ARM

The third board repeats the ESP32-C3's split with a different core:

- **`armv6m/` is only the Cortex-M0+.** `Core` holds the registers, both
  stack pointers and the special registers; `step` executes one Thumb
  instruction against a `Bus` trait (`read`/`write`/`fetch16`/`now`). Unlike
  RISC-V, the exception model belongs to the architecture, so it lives here:
  the NVIC with level-sensitive lines the chip sets after every service, the
  SysTick (computed from the cycle count on demand, not clocked), stacking,
  `EXC_RETURN` and lockup. `WFI`/`WFE` leave a wait flag the chip's run loop
  turns into a jump to the next event. Every encoding was checked against
  `arm-none-eabi-as`.
- **`rp2040/` is the chip.** `SocBus` implements `Bus` and dispatches the
  peripheral windows to one file per block. The RP2040's atomic register
  aliases (+0x1000 XOR, +0x2000 set, +0x3000 clear) and the replication of
  narrow writes are handled once in the dispatch, so no block sees them.
- **The bootrom is code**, as on the ESP32-C3, but reached differently: the
  SDK finds ROM functions through lookup tables at fixed addresses, so the
  model builds a 16 KiB ROM image whose tables point at trap addresses, and
  the run loop runs the Rust function when the pc reaches one.

**Time is `clk_sys` cycles, and the frequency changes under the firmware.**
The SDK starts on the ring oscillator and moves to 125 MHz, arduino-pico to
200 MHz. `Clock` keeps the cycle at which each frequency took over, so cycles
convert to nanoseconds and microseconds exactly across the changes; TIMER
reads true microseconds, and every pin change is stamped in nanoseconds so the
traces the board publishes (at 1e9 Hz) are comparable across a change. The
board's per-step budget is firmware nanoseconds for the same reason.

**PIO is brought up to date, not clocked.** Its state machines run on their
own dividers in time order; the chip catches them up when the firmware
touches PIO or SIO, when a pad level changes, at each service and at the end
of a run. Parking (a state machine waiting on something only the processor or
itself can change), taking delays in one step and jumping whole iterations of
counting loops keep a `Servo` at a few dozen PIO steps per period while every
edge keeps its exact cycle.

**The USB port has a host on it.** `usb.rs` is the device controller and its
dual-ported RAM; the other end is a script that resets the bus, enumerates,
finds the CDC interface in the configuration descriptor and opens it. After
that the console follows the port: output from it and from the UARTs goes to
the console, and typed input goes to USB while the port is open.

**The element is the other boards' again**, with two additions: pins wired to
each other are told to the chip each step, so a GPIO reading a GPIO that
drives the same node sees it at once (an SPI jumper loop needs this), and
releasing RUN powers the chip on again with its flash kept.

## What a macOS front-end needs

Nothing new in the core. A Swift front-end supplies:

1. **A renderer** for the display list. `CGContext` maps onto the opcodes almost
   one-to-one; the only traps are that `FILL_OVAL` must reproduce Canvas2D's quirk of
   deriving the vertical centre from the *width*, and that `POLYLINE` is stroked and
   closed.
2. **Text measurement** via `NSAttributedString.size().width`, handed to `render`.
3. **A frame loop** that calls `analyze_circuit` when `analyze_flag` is set, then
   `run_circuit(iterations)` with a budget derived from elapsed time
   (`160 × iter_count` per second, as the original did), and
   `State::update_display_multipliers(sim_running, elapsed_ms)` — the current-dot
   and power multipliers are a function of how long the frame took (the original
   read the wall clock here), so a loop that skips them leaves the dots frozen.
4. **Menus and dialogs**, which are thin because everything they need is a query:
   `edit_info`/`set_edit_value` generate an edit dialog for any element, `info_lines`
   fills the info panel, `get_info` and `pin_info` describe a hovered part.

`crates/circuit-wasm` is the worked example of that marshalling layer — it is only
marshalling, with no simulation logic of its own.

`web/` (the Canvas2D front-end) is the **reference front-end** for both of these:
it is the functional verification of the core (`node scripts/smoke.mjs` drives the
real wasm build in a real browser) and the migration base for the next UI, so a new
front-end should first match its behaviour, element by element, rather than invent
its own interaction model.

## The second browser front-end (`web-next/`)

`web-next/` is that migration: Svelte 5 (runes) + Vite + TypeScript, reading the same
wasm module as `web/`. The two front-ends are not a rewrite of each other — they
share the core and the interaction model, and the second one exists to carry a
different *shell* around the same document.

**What it reuses unchanged**: the whole of `circuit-core`. The view transform, hit
testing, selection, undo, the display list, the file format and the scopes all live
there, so a gesture here is the same call `web/` makes (`mouseDown`/`mouseDrag`/
`mouseUp`, `wheel`, `key`) and a click cannot mean two different things in the two
front-ends. `web-next/src/lib/renderer.ts`, `elements.ts`, `lzstring.ts` and
`units.ts` are ports of the reference front-end's framework-free modules, kept in
step with it deliberately rather than re-derived.

**What it adds**: a docked chart panel instead of a strip inside the circuit canvas;
an oscilloscope per scope with its own canvas, a DOM legend and live values; the
spectrum and X-Y views drawn from the core's scope read-outs; a measurement panel
listing every probe, meter and recorder; a searchable element palette, a right-click
menu, a command palette over all 330 example circuits, and a shortcut sheet; a
background grid on the canvas (front-end decoration like the dark theme — the
original never painted a grid, so it stays out of the core's display list; its
spacing follows the core's `grid_size` option and coarsens when zoomed out).

**What that required from the core** (and therefore benefits every future front-end):
the visible-window statistics and the frequency estimate, `Scope::spectrum`,
`Scope::grid_geometry`/`pick_plot`/`time_at`/`column_at`, the X-Y ring, the per-plot
setters a properties panel needs, and `Elm::measurement` — which, with
`Elm::export_text`, is bound as `measurementInfo(i)`/`dataRecorderText(i)` and reaches
the panel already formatted (value, unit and the same text the canvas would print).
None of it is front-end-specific: an AppKit front-end gets the same numbers.

**What is deliberately different from `web/`**: the chart panel only takes space when
a scope exists (the reference strip always reserves a quarter of the canvas), the
read-outs are DOM rather than canvas text (selectable, and legible when the circuit
is zoomed out), and there is no mock back-end — a hand-written fake of a surface that
is still being extended would go stale, and a smoke test passing against invented data
is worse than no test. A missing wasm module is reported instead.

**Verification**: `web-next/scripts/smoke.mjs`, the same shape as the reference one —
a real browser, a real wasm build, assertions on behaviour (node voltages, an edit
reaching the core, a drag moving one grid step, a view change repainting, the
spectrum peaking at the source frequency). `web/`'s own smoke test must keep passing:
it is the contract both front-ends are held to.

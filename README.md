# circuitjs-rs

**English** | [简体中文](README.zh-CN.md)

An electronic circuit simulator that runs in your browser. Draw a circuit, watch the
voltages and currents move, and put an **Arduino Uno, ESP32-C3 or Raspberry Pi Pico**
in it running your own compiled program.

### ▶ [Open the simulator](https://xvanturing.github.io/circuitjs-rs/)

Nothing to install, no account.

![A Raspberry Pi Pico reading a potentiometer and writing to an LCD](docs/images/web-next-pico.png)

## Try these first

Each link opens a circuit that is already running:

| Example | What to do |
|---|---|
| [Button and LEDs](https://xvanturing.github.io/circuitjs-rs/?startCircuit=arduino-button-led.txt) (Arduino Uno) | Hold the switch down: all six LEDs light up |
| [Serial echo](https://xvanturing.github.io/circuitjs-rs/?startCircuit=arduino-serial-echo.txt) (Arduino Uno) | Type in the **Serial Console** on the right and press Enter |
| [Joystick and motor](https://xvanturing.github.io/circuitjs-rs/?startCircuit=arduino-joystick-motor.txt) (Arduino Uno) | Push the joystick up or down to drive the motor |
| [Button and LCD](https://xvanturing.github.io/circuitjs-rs/?startCircuit=esp32-button-lcd.txt) (ESP32-C3) | Click the button: the LCD counts the presses |
| [Button, knob and LCD](https://xvanturing.github.io/circuitjs-rs/?startCircuit=pico-button-lcd.txt) (Raspberry Pi Pico) | The LCD shows the potentiometer's reading |

There are more than 300 others in the **Circuits** menu, from a voltage divider to
op-amps, filters, logic gates and power supplies.

## Finding your way around

- **Run and stop** with the green button at the top. **Reset** starts again from zero.
- **Add a part:** click **Elements**, search for it and pick it, then press and
  drag in the circuit to place it. A single click is not enough.
- **Change a value:** double-click the part.
- **Use a switch or button:** click it.
- **Measure a voltage:** right-click and choose **Add Probe Here**.
- **Move around:** scroll to zoom. **Centre Circuit** brings everything back into view.
- **Share your circuit:** **File ▸ Export As Link…** The link contains the whole
  circuit, including the program on the board.

Press `?` for all keyboard shortcuts. The language menu at the top has English,
中文, Français and Русский.

## Run your own program

The simulator runs *compiled* programs, so you compile your sketch on your computer
first and then upload the result.

1. **Install [`arduino-cli`](https://arduino.github.io/arduino-cli/latest/installation/)**
   and the support package for your board. For an Arduino Uno:

   ```bash
   arduino-cli core install arduino:avr
   ```

2. **Compile the sketch.** It must be in a folder of the same name, for example
   `blink/blink.ino`:

   ```bash
   arduino-cli compile --fqbn arduino:avr:uno --output-dir blink/out blink
   ```

3. **Open an example that has your board**, click **Upload** in the **Serial
   Console**, and choose the file from `blink/out`.

| Board | `--fqbn` | File to upload |
|---|---|---|
| Arduino Uno | `arduino:avr:uno` | `blink.ino.hex` |
| Arduino Nano | `arduino:avr:nano` | `blink.ino.hex` |
| ESP32-C3 DevKitM-1 | `esp32:esp32:esp32c3` | `blink.ino.bin` |
| ESP32-C3 Super Mini | `esp32:esp32:nologo_esp32c3_super_mini` | `blink.ino.bin` |
| Raspberry Pi Pico | `rp2040:rp2040:rpipico` | `blink.ino.uf2` |

The ESP32 and Pico packages come from their own package lists:

```bash
arduino-cli core install esp32:esp32 \
  --additional-urls https://espressif.github.io/arduino-esp32/package_esp32_index.json
arduino-cli core install rp2040:rp2040 \
  --additional-urls https://github.com/earlephilhower/arduino-pico/releases/download/global/package_rp2040_index.json
```

Uploading replaces the program, not the wiring: the pins in your sketch have to match
the circuit.

## Parts you can use

- **Basic electronics:** resistors, capacitors, inductors, diodes, transistors,
  op-amps, logic gates, 555 timers, transformers, motors, relays and more
- **Built-in Demo Gallery:** browse over 345 bundled circuits (including 16
  Arduino, ESP32-C3, and Raspberry Pi Pico demos) in **Grid** or **List** mode
  with live rendered circuit preview thumbnails
- **Displays:** 16×2 and 20×4 LCDs, SSD1306 and SH1107 OLEDs, TM1637, MAX7219 LED matrix
  and 8-digit seven-segment display, seven-segment, WS2812 LED strips
- **Sensors:** DHT22, DS18B20, HC-SR04, PIR, MPU-6050, BMP280, BH1750, HX711, gas,
  light and soil moisture
- **Motors:** servo, steppers with A4988 or ULN2003, DC motor with L298N
- **Input and timing:** keypad, rotary encoder, joystick, infrared remote, DS1307
  and DS3231 clocks

## Common questions

**My sketch runs slowly.** That is normal: the simulator works out the whole circuit
many thousands of times for each second of your program. Move **Simulation Speed** to
the right to speed it up.

**The LCD stays blank.** Wait a little: the LCD library pauses for about a second of
program time before it shows anything. If it is still blank, check that the address in
your sketch matches the one in the LCD's settings (`0x27` or `0x3F`).

**Can I paste an `.ino` file straight in?** Not yet. Compile it first, as above.

**What does not work?** Wi-Fi and Bluetooth, and boards not in the table above, such as
the ESP32-S3, the original ESP32 and the Arduino Mega.

## Run it on your own computer

You need [Rust](https://rustup.rs/), [wasm-pack](https://github.com/rustwasm/wasm-pack)
and [Node.js](https://nodejs.org/) (20.19, 22.12, 24 or newer).

```bash
# The example circuits come from the original project; keep the two side by side.
git clone https://github.com/sharpie7/circuitjs1.git
git clone https://github.com/xVanTuring/circuitjs-rs.git
cd circuitjs-rs

rustup target add wasm32-unknown-unknown
wasm-pack build crates/circuit-wasm --target web --out-dir ../../web/pkg

cd web-next
npm install
npm run dev
```

Then open <http://localhost:5174>.

## For developers

circuitjs-rs is a Rust port of [CircuitJS1](https://github.com/pfalstad/circuitjs1).
The simulation is a Rust library with no dependencies, compiled to WebAssembly for the
browser.

| Document | Contents |
|---|---|
| [Technical overview](docs/TECHNICAL.md) | Status, tests, how closely it follows the original, how each part and board is modelled, source layout |
| [Architecture](ARCHITECTURE.md) | Why the code is shaped this way, and how to add another front-end |
| [Arduino](docs/ARDUINO.md), [ESP32](docs/ESP32.md), [Pico](docs/PICO.md) | How each board works inside (in Chinese) |
| [Adding elements](docs/ADDING_ELEMENTS.md), [Testing](docs/TESTING.md) | Guides for contributors (in Chinese) |

## License

GNU General Public License v2.0 or later, the same as the original. See
[`COPYING.txt`](COPYING.txt). CircuitJS1 is Copyright (C) Paul Falstad and Iain Sharp.

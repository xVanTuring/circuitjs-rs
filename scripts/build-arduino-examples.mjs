// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
//
// Builds the shipped Arduino example circuits from their sketches.
//
// `assets/arduino/<name>.ino` is a sketch; `assets/arduino/board.txt` is the
// circuit it runs in (the Uno element with `-` where the firmware goes, six
// LEDs and a button), unless `BOARDS` names another board for it — the LCD
// examples run on `board-lcd.txt` and `board-serial-lcd.txt`, with the
// display on A4/A5. Sketches that use a library need it installed first
// (`lcd-hello` and `serial-lcd` need
// `arduino-cli lib install "LiquidCrystal_I2C@2.0.0"`).
//
// This script compiles each sketch with `arduino-cli`,
// parses the Intel HEX it produces, and writes `assets/arduino/<name>.txt` —
// the board with the program as the element's base64 firmware token.
//
// The generated `.txt` files are committed: someone who wants to look at the
// examples should not need an AVR toolchain, and the front-ends serve these
// files straight from `public/circuits/` (see sync-assets.mjs). Re-run this
// after editing a sketch or the board:
//
//   node scripts/build-arduino-examples.mjs            # write
//   node scripts/build-arduino-examples.mjs --check    # fail if stale
//
// `--check` recompiles and compares, so it catches a sketch that was edited
// without regenerating its circuit. It needs the toolchain; the shipped files
// do not.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..');
const assets = path.join(repoRoot, 'assets', 'arduino');

/** Sketches, in the order the byte-count report lists them. */
const SKETCHES = [
  'led-chase',
  'button-led',
  'serial-echo',
  'lcd-hello',
  'serial-lcd',
  'neopixel-rainbow',
  'keypad-serial',
  'encoder-serial',
  'serial-link',
  'joystick-motor',
  'max7219-clock',
  'sh1107-oled',
  'oled-ssd1306',
  'tm1637-timer',
  'servo-sweep',
  'dht22-lcd',
];

/**
 * A second sketch for a board with a second Uno: its firmware goes into the
 * second Uno line with "-". It is compiled with its example but is not an
 * example of its own.
 */
const COMPANIONS = {
  'serial-link': 'serial-link-rx',
};

/**
 * The board a sketch runs in, when it is not the shared `board.txt`. A sketch
 * that needs other parts than six LEDs and a button gets a board of its own;
 * the splice is the same either way.
 */
const BOARDS = {
  'lcd-hello': 'board-lcd.txt',
  'serial-lcd': 'board-serial-lcd.txt',
  'neopixel-rainbow': 'board-neopixel.txt',
  'keypad-serial': 'board-keypad.txt',
  'encoder-serial': 'board-encoder.txt',
  'serial-link': 'board-serial-link.txt',
  'joystick-motor': 'board-joystick-motor.txt',
  'max7219-clock': 'board-max7219-clock.txt',
  'sh1107-oled': 'board-sh1107-oled.txt',
  'oled-ssd1306': 'board-oled-ssd1306.txt',
  'tm1637-timer': 'board-tm1637-timer.txt',
  'servo-sweep': 'board-servo-sweep.txt',
  'dht22-lcd': 'board-dht22-lcd.txt',
};

/** The FQBN the examples are built for; the element emulates this board. */
const FQBN = 'arduino:avr:uno';

/** Where `arduino-cli` lives: `$ARDUINO_CLI`, else the PATH, else Homebrew. */
function cliPath() {
  if (process.env.ARDUINO_CLI) return process.env.ARDUINO_CLI;
  const candidates = ['arduino-cli', '/opt/homebrew/bin/arduino-cli', '/usr/local/bin/arduino-cli'];
  for (const c of candidates) {
    try {
      execFileSync(c, ['version'], { stdio: 'ignore' });
      return c;
    } catch {
      /* try the next one */
    }
  }
  fail('arduino-cli not found; set $ARDUINO_CLI to its path');
}

function fail(message) {
  process.stderr.write(`build-arduino-examples: ${message}\n`);
  process.exit(1);
}

/**
 * Parse Intel HEX into the program image the element carries.
 *
 * Only the record types the Arduino toolchain emits: data (`00`), end of file
 * (`01`), extended segment (`02`) and extended linear (`04`) addresses. Gaps
 * are filled with `0xFF`, the erased level, exactly as the core's own loader
 * does — the base64 token then decodes to the same bytes the element would
 * have loaded from the HEX file.
 */
function parseIntelHex(text) {
  const bytes = new Map();
  let base = 0;
  let high = 0;
  for (const [index, raw] of text.split('\n').entries()) {
    const line = raw.trim();
    if (line.length === 0) continue;
    if (!line.startsWith(':')) fail(`line ${index + 1}: not an Intel HEX record`);
    const body = line.slice(1);
    const count = parseInt(body.slice(0, 2), 16);
    const addr = parseInt(body.slice(2, 6), 16);
    const type = parseInt(body.slice(6, 8), 16);
    const data = [];
    for (let i = 0; i < count; i++) {
      data.push(parseInt(body.slice(8 + i * 2, 10 + i * 2), 16));
    }
    const sum = [count, (addr >> 8) & 0xff, addr & 0xff, type, ...data].reduce((a, b) => a + b, 0);
    const check = parseInt(body.slice(8 + count * 2, 10 + count * 2), 16);
    if ((sum + check) & 0xff) fail(`line ${index + 1}: bad checksum`);
    if (type === 0x00) {
      for (const [i, b] of data.entries()) {
        const at = base + addr + i;
        bytes.set(at, b);
        if (at + 1 > high) high = at + 1;
      }
    } else if (type === 0x01) {
      break;
    } else if (type === 0x02) {
      base = ((data[0] << 8) | data[1]) << 4;
    } else if (type === 0x04) {
      base = ((data[0] << 24) | (data[1] << 16)) >>> 0;
    } else if (type !== 0x03 && type !== 0x05) {
      fail(`line ${index + 1}: unsupported record type ${type}`);
    }
  }
  const start = Math.min(...bytes.keys());
  const image = Buffer.alloc(high - start, 0xff);
  for (const [at, b] of bytes) image[at - start] = b;
  return { start, image };
}

/**
 * URL-safe base64, which is what the circuit file's tokenizer can carry: it
 * splits fields on `+`, so the standard alphabet would truncate the token
 * (`crates/circuit-core/src/avr.rs`, `b64_encode`).
 */
function base64(bytes) {
  return bytes.toString('base64').replaceAll('+', '-').replaceAll('/', '_');
}

function compile(cli, name, outDir) {
  const source = path.join(assets, `${name}.ino`);
  if (!fs.existsSync(source)) fail(`${path.relative(repoRoot, source)} is missing`);
  // arduino-cli insists the sketch sit in a directory of its own name.
  const sketchDir = path.join(outDir, name);
  fs.mkdirSync(sketchDir, { recursive: true });
  fs.copyFileSync(source, path.join(sketchDir, `${name}.ino`));
  const buildDir = path.join(outDir, `${name}-build`);
  execFileSync(cli, ['compile', '--fqbn', FQBN, '--output-dir', buildDir, path.join(sketchDir, `${name}.ino`)], {
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  const hex = path.join(buildDir, `${name}.ino.hex`);
  if (!fs.existsSync(hex)) fail(`${name}: arduino-cli produced no .hex`);
  return { hex: fs.readFileSync(hex, 'utf8') };
}

/**
 * The board template with each firmware image spliced into an Uno element's
 * line, in order: the example's own first, then its companion's.
 */
function circuit(name, images) {
  const boardName = BOARDS[name] ?? 'board.txt';
  const board = fs.readFileSync(path.join(assets, boardName), 'utf8');
  const lines = board.split('\n');
  const unos = lines.flatMap((l, i) => (l.startsWith('217 ') ? [i] : []));
  if (unos.length !== images.length) {
    fail(`${boardName} has ${unos.length} Arduino Uno element line(s) (starting with "217 "); ${name} needs ${images.length}`);
  }
  for (const [uno, image] of unos.map((u, i) => [u, images[i]])) {
    const fields = lines[uno].split(' ');
    if (fields.at(-1) !== '-') fail(`${boardName}'s Uno lines should end with "-" where the firmware goes`);
    fields[fields.length - 1] = base64(image);
    lines[uno] = fields.join(' ');
  }
  return { text: lines.join('\n') };
}

function main() {
  const check = process.argv.includes('--check');
  const cli = cliPath();
  const outDir = fs.mkdtempSync(path.join(os.tmpdir(), 'arduino-examples-'));
  let stale = 0;
  try {
    for (const name of SKETCHES) {
      const built = compile(cli, name, outDir);
      const parsed = parseIntelHex(built.hex);
      const images = [parsed.image];
      if (COMPANIONS[name]) images.push(parseIntelHex(compile(cli, COMPANIONS[name], outDir).hex).image);
      const { text } = circuit(name, images);
      const target = path.join(assets, `${name}.txt`);
      const exists = fs.existsSync(target);
      if (check) {
        const same = exists && fs.readFileSync(target, 'utf8') === text;
        if (!same) {
          stale++;
          process.stderr.write(`build-arduino-examples: ${name}.txt is out of date\n`);
        }
        continue;
      }
      fs.writeFileSync(target, text);
      process.stdout.write(
        `build-arduino-examples: ${name}.txt — ${parsed.image.length} B of firmware at 0x${parsed.start.toString(16)}, ` +
          `${text.length} B of circuit\n`,
      );
    }
  } finally {
    fs.rmSync(outDir, { recursive: true, force: true });
  }
  if (check && stale > 0) fail(`${stale} example circuit(s) need rebuilding`);
  if (check) process.stdout.write('build-arduino-examples: all examples are up to date\n');
}

main();

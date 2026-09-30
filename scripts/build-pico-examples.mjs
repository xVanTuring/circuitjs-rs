// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
//
// Builds the shipped Raspberry Pi Pico example circuits from their sketches.
//
// `assets/pico/<name>.ino` is a sketch and `BOARDS` names the circuit it runs
// in: a Raspberry Pi Pico element (dump type 240) with `-` where the firmware
// goes, plus its parts. This script compiles each sketch with `arduino-cli`
// for `rp2040:rp2040:rpipico` with `usbstack=nousb` (the sketches talk on
// Serial1, UART0), takes the raw flash image (`<sketch>.ino.bin`, from offset
// 0: boot2, the OTA stub, the program), packs it the way the element saves
// flash (`crates/circuit-core/src/rp2040/uf2.rs`, `pack`: a tag, the length,
// then the used 4 KiB sectors), and writes `assets/pico/<name>.txt`.
//
// It needs the arduino-pico core and the libraries the sketches use,
// installed by whoever runs it:
//
//   arduino-cli core install rp2040:rp2040@6.1.0
//   arduino-cli lib install "LiquidCrystal_I2C@2.0.0"
//
// It is a script of its own, like build-esp32-examples.mjs, so that checking
// the other examples never needs this toolchain. The generated `.txt` files
// are committed:
//
//   node scripts/build-pico-examples.mjs            # write
//   node scripts/build-pico-examples.mjs --check    # fail if stale
//
// An arduino-pico build is byte-for-byte repeatable from another build
// directory once the build date is pinned with SOURCE_DATE_EPOCH, so
// `--check` compares the circuits exactly.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..');
const assets = path.join(repoRoot, 'assets', 'pico');

/** Sketches, and the board circuit each one runs in. */
const SKETCHES = ['button-lcd'];
const BOARDS = {
  'button-lcd': 'board-lcd.txt',
};

const FQBN = 'rp2040:rp2040:rpipico:usbstack=nousb';
const BOARD_TYPE = '240';

/** The packed form (`uf2.rs`). */
const SECTOR = 0x1000;
const ERASED = 0xff;
const PACK_TAG = Buffer.from('RPFL', 'latin1');

function fail(message) {
  process.stderr.write(`build-pico-examples: ${message}\n`);
  process.exit(1);
}

/** Where `arduino-cli` lives: `$ARDUINO_CLI`, else the PATH, else Homebrew. */
function cliPath() {
  if (process.env.ARDUINO_CLI) return process.env.ARDUINO_CLI;
  for (const c of ['arduino-cli', '/opt/homebrew/bin/arduino-cli', '/usr/local/bin/arduino-cli']) {
    try {
      execFileSync(c, ['version'], { stdio: 'ignore' });
      return c;
    } catch {
      /* try the next one */
    }
  }
  fail('arduino-cli not found; set $ARDUINO_CLI to its path');
}

function compile(cli, name, outDir) {
  const source = path.join(assets, `${name}.ino`);
  if (!fs.existsSync(source)) fail(`${path.relative(repoRoot, source)} is missing`);
  // arduino-cli insists the sketch sit in a directory of its own name.
  const sketchDir = path.join(outDir, name);
  fs.mkdirSync(sketchDir, { recursive: true });
  fs.copyFileSync(source, path.join(sketchDir, `${name}.ino`));
  const buildDir = path.join(outDir, `${name}-build`);
  execFileSync(
    cli,
    ['compile', '--fqbn', FQBN, '--build-path', path.join(outDir, `${name}-cache`), '--output-dir', buildDir, sketchDir],
    {
      stdio: ['ignore', 'pipe', 'inherit'],
      // Pins __DATE__/__TIME__ (the binary info carries a build date).
      env: { ...process.env, SOURCE_DATE_EPOCH: '0' },
    },
  );
  const bin = path.join(buildDir, `${name}.ino.bin`);
  if (!fs.existsSync(bin)) fail(`${name}: arduino-cli produced no .bin`);
  return fs.readFileSync(bin);
}

/** Every run of sectors that are not all erased, behind a tag and the size. */
function pack(flash) {
  const parts = [PACK_TAG, u32(flash.length)];
  const used = (s) => flash.subarray(s, Math.min(s + SECTOR, flash.length)).some((b) => b !== ERASED);
  let s = 0;
  while (s < flash.length) {
    if (!used(s)) {
      s += SECTOR;
      continue;
    }
    const start = s;
    while (s < flash.length && used(s)) s += SECTOR;
    const end = Math.min(s, flash.length);
    parts.push(u32(start), u32(end - start), flash.subarray(start, end));
  }
  return Buffer.concat(parts);
}

function u32(v) {
  const b = Buffer.alloc(4);
  b.writeUInt32LE(v);
  return b;
}

/** URL-safe base64, which the circuit file's tokenizer can carry. */
function base64(bytes) {
  return bytes.toString('base64').replaceAll('+', '-').replaceAll('/', '_');
}

/** The board template with the firmware spliced into the board element's line. */
function circuit(name, token) {
  const boardName = BOARDS[name];
  const board = fs.readFileSync(path.join(assets, boardName), 'utf8');
  const lines = board.split('\n');
  const at = lines.findIndex((l) => l.startsWith(`${BOARD_TYPE} `));
  if (at < 0) fail(`${boardName} has no Pico board line (one starting with "${BOARD_TYPE} ")`);
  const fields = lines[at].split(' ');
  if (fields.at(-1) !== '-') fail(`${boardName}'s board line should end with "-" where the firmware goes`);
  fields[fields.length - 1] = token;
  lines[at] = fields.join(' ');
  return lines.join('\n');
}

function main() {
  const check = process.argv.includes('--check');
  const cli = cliPath();
  const outDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pico-examples-'));
  let stale = 0;
  try {
    for (const name of SKETCHES) {
      const flash = compile(cli, name, outDir);
      // boot2 at 0 and the vector table behind it: a raw image from offset 0.
      if (flash.readUInt32LE(0x100) >>> 24 !== 0x20) fail(`${name}: the .bin does not start with boot2 and a vector table`);
      const packed = pack(flash);
      const text = circuit(name, base64(packed));
      const target = path.join(assets, `${name}.txt`);
      if (check) {
        if (!fs.existsSync(target) || fs.readFileSync(target, 'utf8') !== text) {
          stale++;
          process.stderr.write(`build-pico-examples: ${name}.txt is out of date\n`);
        }
        continue;
      }
      fs.writeFileSync(target, text);
      process.stdout.write(
        `build-pico-examples: ${name}.txt — ${flash.length} B image, ${packed.length} B packed, ` +
          `${text.length} B of circuit\n`,
      );
    }
  } finally {
    fs.rmSync(outDir, { recursive: true, force: true });
  }
  if (check && stale > 0) fail(`${stale} example circuit(s) need rebuilding`);
  if (check) process.stdout.write('build-pico-examples: all examples are up to date\n');
}

main();

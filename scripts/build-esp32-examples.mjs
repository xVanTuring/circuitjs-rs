// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
//
// Builds the shipped ESP32-C3 example circuits from their sketches.
//
// `assets/esp32/<name>.ino` is a sketch and `BOARDS` names the circuit it runs
// in: an ESP32-C3-DevKitM-1 element with `-` where the firmware goes, plus its
// parts. This script compiles each sketch with `arduino-cli` for
// `esp32:esp32:esp32c3` (default board options: "USB CDC On Boot" off, so
// `Serial` is UART0), lays the application image out the way an upload of the
// `.bin` does — the partition table at 0x8000, the application at 0x10000, the
// rest erased — packs it the way the element saves flash
// (`crates/circuit-core/src/esp32c3/firmware.rs`, `pack`), and writes
// `assets/esp32/<name>.txt`.
//
// It needs the ESP32 core and the libraries the sketches use, installed by
// whoever runs it:
//
//   arduino-cli core install esp32:esp32@3.3.11
//   arduino-cli lib install "LiquidCrystal_I2C@2.0.0"
//
// It is a script of its own, not a mode of build-arduino-examples.mjs, so that
// checking the AVR examples never needs the ESP32 toolchain.
//
// The generated `.txt` files are committed, as the Arduino examples are:
//
//   node scripts/build-esp32-examples.mjs            # write
//   node scripts/build-esp32-examples.mjs --check    # fail if stale
//
// An ESP32 build is not byte-for-byte repeatable: the image carries the ELF
// file's hash, and the ELF records where it was built. `--check` therefore
// compares everything but that hash and the image digests that cover it
// (see `comparableImage`); the build dates are pinned with
// SOURCE_DATE_EPOCH.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..');
const assets = path.join(repoRoot, 'assets', 'esp32');

/** Sketches, and the board circuit each one runs in. */
const SKETCHES = ['button-lcd'];
const BOARDS = {
  'button-lcd': 'board-lcd.txt',
};

const FQBN = 'esp32:esp32:esp32c3';

/** Layout constants of an uploaded application image (`firmware.rs`). */
const PARTITION_TABLE_OFFSET = 0x8000;
const APP_OFFSET = 0x10000;
const SECTOR = 0x1000;
const ERASED = 0xff;
const PACK_TAG = Buffer.from('C3FL', 'latin1');

function fail(message) {
  process.stderr.write(`build-esp32-examples: ${message}\n`);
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
      // The core's start-up report embeds __DATE__ and __TIME__; GCC takes
      // them from here instead of the clock, so rebuilding changes nothing.
      env: { ...process.env, SOURCE_DATE_EPOCH: '0' },
    },
  );
  const app = path.join(buildDir, `${name}.ino.bin`);
  const table = path.join(buildDir, `${name}.ino.partitions.bin`);
  if (!fs.existsSync(app) || !fs.existsSync(table)) fail(`${name}: arduino-cli produced no .bin`);
  return { app: fs.readFileSync(app), table: fs.readFileSync(table) };
}

/** The flash an upload of the application image leaves (`flash_from_upload`). */
function flashFor({ app, table }) {
  if (app[0] !== 0xe9) fail('the application image does not start with the 0xE9 magic byte');
  const flash = Buffer.alloc(APP_OFFSET + app.length, ERASED);
  table.copy(flash, PARTITION_TABLE_OFFSET);
  app.copy(flash, APP_OFFSET);
  return flash;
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

/**
 * The application image inside a circuit's firmware token, with the bytes a
 * rebuild changes even from the same source blanked: the ELF file's SHA-256
 * in the app description (`esp_app_desc_t.app_elf_sha256`, 144 bytes into
 * the first segment, which starts 32 bytes into the image), and the image's
 * own checksum byte and SHA-256 at its end. The ELF records the temporary
 * build directory, so its hash differs between runs.
 */
function comparableImage(circuitText) {
  const line = circuitText.split('\n').find((l) => l.startsWith('226 '));
  if (line === undefined) return null;
  const packed = Buffer.from(line.split(' ').at(-1).replaceAll('-', '+').replaceAll('_', '/'), 'base64');
  if (!packed.subarray(0, 4).equals(PACK_TAG)) return null;
  const flash = Buffer.alloc(packed.readUInt32LE(4), ERASED);
  for (let at = 8; at + 8 <= packed.length; ) {
    const start = packed.readUInt32LE(at);
    const len = packed.readUInt32LE(at + 4);
    packed.copy(flash, start, at + 8, at + 8 + len);
    at += 8 + len;
  }
  const app = Buffer.from(flash.subarray(APP_OFFSET));
  app.fill(0, 32 + 144, 32 + 176);
  app.fill(0, app.length - 33);
  return { app, rest: circuitText.replace(line, line.split(' ').slice(0, -1).join(' ')) };
}

/** Whether two generated circuits differ only in what a rebuild changes. */
function sameBuild(a, b) {
  const x = comparableImage(a);
  const y = comparableImage(b);
  return x !== null && y !== null && x.rest === y.rest && x.app.equals(y.app);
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
  const at = lines.findIndex((l) => l.startsWith('226 '));
  if (at < 0) fail(`${boardName} has no ESP32-C3 board line (one starting with "226 ")`);
  const fields = lines[at].split(' ');
  if (fields.at(-1) !== '-') fail(`${boardName}'s board line should end with "-" where the firmware goes`);
  fields[fields.length - 1] = token;
  lines[at] = fields.join(' ');
  return lines.join('\n');
}

function main() {
  const check = process.argv.includes('--check');
  const cli = cliPath();
  const outDir = fs.mkdtempSync(path.join(os.tmpdir(), 'esp32-examples-'));
  let stale = 0;
  try {
    for (const name of SKETCHES) {
      const built = compile(cli, name, outDir);
      const packed = pack(flashFor(built));
      const text = circuit(name, base64(packed));
      const target = path.join(assets, `${name}.txt`);
      if (check) {
        if (!fs.existsSync(target) || !sameBuild(fs.readFileSync(target, 'utf8'), text)) {
          stale++;
          process.stderr.write(`build-esp32-examples: ${name}.txt is out of date\n`);
        }
        continue;
      }
      fs.writeFileSync(target, text);
      process.stdout.write(
        `build-esp32-examples: ${name}.txt — ${built.app.length} B application, ${packed.length} B packed, ` +
          `${text.length} B of circuit\n`,
      );
    }
  } finally {
    fs.rmSync(outDir, { recursive: true, force: true });
  }
  if (check && stale > 0) fail(`${stale} example circuit(s) need rebuilding`);
  if (check) process.stdout.write('build-esp32-examples: all examples are up to date\n');
}

main();

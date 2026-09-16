// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
//
// Copies the reference checkout's example circuits into a front-end's public/.
//
// The 330 example circuits and setuplist.txt live in the Java original, which
// is a read-only reference for this project. They are data, not code, so they
// are copied rather than vendored into the repository; the copy is skipped when
// a stamp file shows the source has not changed, which keeps `npm run dev` and
// `npm run build` cheap. A missing reference is a warning, not an error: the
// front-end still builds and runs, just with an empty Circuits menu.
//
// Shared by every front-end so the two of them cannot drift:
//
//   node scripts/sync-assets.mjs --root web
//   node scripts/sync-assets.mjs --root web-next
//
// The reference checkout is `$CIRCUITJS1_DIR` when that is set, otherwise a
// sibling of this repository (`../circuitjs1`), the same convention the Rust
// examples and tests use.

import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..');

function usage(message) {
  process.stderr.write(`sync-assets: ${message}\n`);
  process.stderr.write('usage: node scripts/sync-assets.mjs --root <front-end directory>\n');
  process.exit(2);
}

function parseRoot(argv) {
  // `--root` is resolved against the repository root, not the working directory:
  // npm runs the pre-hooks from inside the front-end's own package directory, so
  // both front-ends can spell their own directory the same way.
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--root') {
      const value = argv[i + 1];
      if (!value) usage('--root needs a directory');
      return path.resolve(repoRoot, value);
    }
    if (argv[i].startsWith('--root=')) {
      return path.resolve(repoRoot, argv[i].slice('--root='.length));
    }
  }
  usage('missing --root');
}

const webRoot = parseRoot(process.argv.slice(2));
const reference = process.env.CIRCUITJS1_DIR
  ? path.resolve(process.env.CIRCUITJS1_DIR, 'src/com/lushprojects/circuitjs1/public')
  : path.resolve(repoRoot, '..', 'circuitjs1', 'src', 'com', 'lushprojects', 'circuitjs1', 'public');
const source = path.join(reference, 'circuits');
const publicDir = path.join(webRoot, 'public');
const stampFile = path.join(publicDir, '.sync-stamp.json');

/**
 * This project's own Arduino examples, which live in the repository rather
 * than in the reference checkout: `assets/arduino/<name>.txt` is a circuit
 * carrying a compiled sketch, built by `scripts/build-arduino-examples.mjs`.
 *
 * They are copied in under an `arduino-` prefix — the menu names *are* the
 * file names, and this way they cannot collide with a reference circuit no
 * matter what the reference grows next — and listed as their own group at the
 * end of `setuplist.txt`. `board.txt` is the template the generator splices
 * firmware into, not a circuit to open, so it stays behind.
 */
const examples = path.join(repoRoot, 'assets', 'arduino');
const EXAMPLE_GROUP = 'Arduino';
const EXAMPLES = [
  ['led-chase', 'LED Chaser'],
  ['button-led', 'Button and LEDs'],
  ['serial-echo', 'Serial Echo'],
  ['lcd-hello', 'I2C LCD 16x2'],
  ['serial-lcd', 'Serial to LCD'],
];

/** The examples as `setuplist.txt` lines, in the original's menu dialect. */
function exampleMenu() {
  const lines = [`+${EXAMPLE_GROUP}`];
  for (const [name, label] of EXAMPLES) lines.push(`arduino-${name}.txt ${label}`);
  lines.push('-');
  return `${lines.join('\n')}\n`;
}

function warn(message) {
  process.stdout.write(`sync-assets: ${message}\n`);
}

function fingerprint(dir) {
  const hash = createHash('sha1');
  let files = 0;
  let bytes = 0;
  if (!fs.existsSync(dir)) {
    hash.update('missing');
    return { hash: hash.digest('hex'), files, bytes };
  }
  const walk = (d) => {
    const entries = fs.readdirSync(d, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1));
    for (const entry of entries) {
      const full = path.join(d, entry.name);
      if (entry.isDirectory()) {
        walk(full);
        continue;
      }
      const stat = fs.statSync(full);
      files++;
      bytes += stat.size;
      hash.update(`${path.relative(dir, full)}:${stat.size}:${Math.round(stat.mtimeMs)}`);
    }
  };
  walk(dir);
  hash.update(String(files));
  return { hash: hash.digest('hex'), files, bytes };
}

/** Copy the examples into `public/circuits/` under their menu names. */
function copyExamples() {
  const target = path.join(publicDir, 'circuits');
  fs.mkdirSync(target, { recursive: true });
  let copied = 0;
  for (const [name] of EXAMPLES) {
    const from = path.join(examples, `${name}.txt`);
    if (!fs.existsSync(from)) {
      warn(`assets/arduino/${name}.txt is missing; run scripts/build-arduino-examples.mjs`);
      continue;
    }
    fs.copyFileSync(from, path.join(target, `arduino-${name}.txt`));
    copied++;
  }
  return copied;
}

function copyTree(from, to) {
  fs.mkdirSync(to, { recursive: true });
  let copied = 0;
  for (const entry of fs.readdirSync(from, { withFileTypes: true })) {
    const src = path.join(from, entry.name);
    const dst = path.join(to, entry.name);
    if (entry.isDirectory()) {
      copied += copyTree(src, dst);
    } else {
      fs.copyFileSync(src, dst);
      copied++;
    }
  }
  return copied;
}

function readStamp() {
  try {
    return JSON.parse(fs.readFileSync(stampFile, 'utf8'));
  } catch {
    return null;
  }
}

function main() {
  fs.mkdirSync(publicDir, { recursive: true });

  const haveReference =
    fs.existsSync(source) && fs.existsSync(path.join(reference, 'setuplist.txt'));
  if (!haveReference) {
    warn(`reference circuits not found at ${source}`);
    warn("the Circuits menu will list this project's own Arduino examples only");
  }

  // Both trees go into the stamp: the examples are part of what was copied, so
  // editing one has to re-run the copy even when the reference has not moved.
  const current = fingerprint(source);
  const own = fingerprint(examples);
  const hash = createHash('sha1').update(`${current.hash}:${own.hash}`).digest('hex');
  const stamp = readStamp();
  if (stamp && stamp.hash === hash) {
    process.stdout.write(
      `sync-assets: up to date (${current.files} circuits, ${
        EXAMPLES.length
      } examples, ${(current.bytes / 1024).toFixed(0)} KiB)\n`,
    );
    return;
  }

  // The menu is the reference's list with this project's group appended. The
  // group has to be its own block (`+Name` … `-`), which is why the reference
  // file — appended to, not rewritten — must end on a complete line.
  const referenceList = haveReference
    ? fs.readFileSync(path.join(reference, 'setuplist.txt'), 'utf8').replace(/\n*$/, '\n')
    : '### setuplist.txt first line must be a comment\n';
  fs.writeFileSync(path.join(publicDir, 'setuplist.txt'), referenceList + exampleMenu());

  const copied = haveReference ? copyTree(source, path.join(publicDir, 'circuits')) : 0;
  const ownCopied = copyExamples();
  fs.writeFileSync(
    stampFile,
    JSON.stringify(
      // `hash` last: the reference's own hash is inside `current`, and this
      // stamp's key is the pair.
      { ...current, referenceHash: current.hash, examplesHash: own.hash, hash, copiedAt: new Date().toISOString() },
      null,
      2,
    ),
  );
  process.stdout.write(
    `sync-assets: copied ${copied} circuits + ${ownCopied} examples and setuplist.txt into ${
      path.relative(process.cwd(), publicDir) || '.'
    }/ (${(current.bytes / 1024).toFixed(0)} KiB)\n`,
  );
}

main();

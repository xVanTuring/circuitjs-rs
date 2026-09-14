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

function warn(message) {
  process.stdout.write(`sync-assets: ${message}\n`);
}

function fingerprint(dir) {
  const hash = createHash('sha1');
  let files = 0;
  let bytes = 0;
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
  if (!fs.existsSync(source) || !fs.existsSync(path.join(reference, 'setuplist.txt'))) {
    warn(`reference circuits not found at ${source}`);
    warn('the app will build, but the Circuits menu will be empty');
    fs.mkdirSync(publicDir, { recursive: true });
    return;
  }

  const current = fingerprint(source);
  const stamp = readStamp();
  if (stamp && stamp.hash === current.hash) {
    process.stdout.write(
      `sync-assets: up to date (${current.files} circuits, ${(current.bytes / 1024).toFixed(0)} KiB)\n`,
    );
    return;
  }

  fs.mkdirSync(publicDir, { recursive: true });
  fs.copyFileSync(path.join(reference, 'setuplist.txt'), path.join(publicDir, 'setuplist.txt'));
  const copied = copyTree(source, path.join(publicDir, 'circuits'));
  fs.writeFileSync(stampFile, JSON.stringify({ ...current, copiedAt: new Date().toISOString() }, null, 2));
  process.stdout.write(
    `sync-assets: copied ${copied} circuits and setuplist.txt into ${path.relative(process.cwd(), publicDir) || '.'}/ (${
      (current.bytes / 1024).toFixed(0)
    } KiB)\n`,
  );
}

main();

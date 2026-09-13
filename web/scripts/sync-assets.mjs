// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
//
// Copies the reference checkout's example circuits into web/public/.
//
// The 330 example circuits and setuplist.txt live in the Java original, which
// is a read-only reference for this project. They are data, not code, so they
// are copied rather than vendored into the repository; the copy is skipped when
// a stamp file shows the source has not changed, which keeps `npm run dev` and
// `npm run build` cheap. A missing reference is a warning, not an error: the
// front-end still builds and runs, just with an empty Circuits menu.

import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const webRoot = path.resolve(here, '..');
const reference = path.resolve(webRoot, '..', '..', 'circuitjs1', 'src', 'com', 'lushprojects', 'circuitjs1', 'public');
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
    `sync-assets: copied ${copied} circuits and setuplist.txt into public/ (${(current.bytes / 1024).toFixed(0)} KiB)\n`,
  );
}

main();

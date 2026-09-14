// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
//
// Headless smoke test for the modern front-end: serve dist/, drive the page with
// Playwright and assert behaviour — node voltages, an edit reaching the core, a view
// change repainting the canvas, share links round-tripping. Never pixels-as-truth,
// except where "the canvas is stale" is exactly the bug under test.
//
//   npm run smoke          # sync assets + build, then run this
//   node scripts/smoke.mjs # reuse an existing dist/

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const webRoot = path.resolve(here, '..');
const dist = path.join(webRoot, 'dist');
const shotDir = path.join(webRoot, 'screenshots');

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.wasm': 'application/wasm',
  '.txt': 'text/plain; charset=utf-8',
  '.png': 'image/png',
  '.svg': 'image/svg+xml',
};

function fail(message) {
  process.stdout.write(`FAIL  ${message}\n`);
  process.exitCode = 1;
}

function check(label, condition, detail = '') {
  const mark = condition ? 'ok  ' : 'FAIL';
  process.stdout.write(`${mark}  ${label}${detail ? ` — ${detail}` : ''}\n`);
  if (!condition) process.exitCode = 1;
  return condition;
}

function ensureBuild() {
  if (fs.existsSync(path.join(dist, 'index.html'))) return;
  process.stdout.write('dist/ is missing; running `vite build` first\n');
  const res = spawnSync('npx', ['vite', 'build'], { cwd: webRoot, stdio: 'inherit', shell: false });
  if (res.status !== 0) {
    process.stdout.write('build failed\n');
    process.exit(1);
  }
}

function serve(root) {
  const server = http.createServer((req, res) => {
    const url = new URL(req.url ?? '/', 'http://localhost');
    let file = path.join(root, decodeURIComponent(url.pathname));
    if (!file.startsWith(root)) {
      res.writeHead(403).end('forbidden');
      return;
    }
    if (fs.existsSync(file) && fs.statSync(file).isDirectory()) file = path.join(file, 'index.html');
    if (!fs.existsSync(file)) {
      res.writeHead(404, { 'content-type': 'text/plain' }).end('not found');
      return;
    }
    res.writeHead(200, { 'content-type': MIME[path.extname(file)] ?? 'application/octet-stream' });
    fs.createReadStream(file).pipe(res);
  });
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => resolve({ server, port: server.address().port }));
  });
}

async function main() {
  ensureBuild();
  const { chromium } = await import('playwright');
  const { server, port } = await serve(dist);
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1280, height: 860 } });

  const consoleErrors = [];
  page.on('console', (msg) => {
    if (msg.type() === 'error') consoleErrors.push(msg.text());
  });
  page.on('pageerror', (err) => consoleErrors.push(`pageerror: ${err.message}`));

  const base = `http://127.0.0.1:${port}/index.html`;
  const open = async (query = '') => {
    const url = `${base}${query ? `?${query}` : ''}`;
    process.stdout.write(`opening ${url}\n`);
    await page.goto(url, { waitUntil: 'load' });
    await page.waitForFunction(() => window.__sim && window.__sim.isReady(), null, { timeout: 20000 });
    await page.waitForTimeout(300);
  };

  await open();

  const kind = await page.evaluate(() => window.__sim.kind);
  const note = await page.evaluate(() => window.__sim.note);
  process.stdout.write(`back-end: ${kind}${note ? ` (${note})` : ''}\n`);
  check('the wasm core loaded', kind === 'wasm', note);

  // The example circuits are copied out of the reference checkout by
  // ../scripts/sync-assets.mjs; without them this fetch 404s.
  await page.evaluate(() => window.__sim.loadCircuit('voltdivide.txt'));
  await page.evaluate(() => window.__sim.step(160));
  const example = await page.evaluate(() => ({
    elements: window.__sim.elementCount(),
    texts: window.__sim.drawnTexts(),
    status: window.__sim.status(),
  }));
  check('an example circuit loads from /circuits', example.elements === 15, `${example.elements} elements`);
  check('the example circuit is drawn', example.texts.length > 0, JSON.stringify(example.texts));

  // A 10 V source across three resistors with the taps drawn: 5 V, 7.5 V and 2.5 V
  // are the divider's own values, so they can only be there if it really simulated.
  check(
    'the divider taps read their calculated voltages',
    ['5 V', '7.5 V', '2.5 V'].every((v) => example.texts.includes(v)),
    JSON.stringify(example.texts),
  );

  // A 10 V source across two 1 kΩ resistors with an analog output at the tap: the
  // tap must read 5 V. Same fixture the core's own editor tests use.
  const divider = [
    '$ 1 0.000005 10.20027730826997 50 5 50 0.00000000005',
    'v 0 48 0 0 0 0 40 10 0 0 0.5',
    'g 0 48 0 64 0',
    'w 0 0 48 0 0',
    'r 48 0 48 32 0 1000',
    'r 48 32 48 48 0 1000',
    'w 48 48 0 48 0',
    'O 48 32 80 32 1',
    '',
  ].join('\n');
  const skipped = await page.evaluate((text) => window.__sim.loadText(text, 'smoke divider'), divider);
  await page.evaluate(() => window.__sim.step(160));
  check('the divider parsed completely', skipped === 0, `${skipped} line(s) skipped`);

  const texts = await page.evaluate(() => window.__sim.drawnTexts());
  check('the tap reads 5 V', texts.includes('5 V'), `drawn: ${JSON.stringify(texts)}`);

  const dividerCount = await page.evaluate(() => window.__sim.elementCount());
  check('every divider element was built', dividerCount === 7, `${dividerCount} elements`);

  const sample = await page.evaluate(() => window.__sim.pixelSample());
  check(
    'the canvas is not blank',
    sample.distinct > 1 && sample.nonBackground > 100,
    `${sample.distinct} distinct colours, ${sample.nonBackground} drawn samples`,
  );

  const info = await page.evaluate(() => window.__sim.infoLines());
  check('the read-out reports the clock', info.some((l) => l.startsWith('t = ')), JSON.stringify(info));

  // Double-clicking an element must open the generated editor, and the numeric
  // shorthand the original accepts (`2k2` = 2200) must reach the core.
  const body = await page.evaluate(() => {
    const v = Array.from(window.__sim.sim.view());
    const r = document.querySelector('.canvas-wrap canvas').getBoundingClientRect();
    // The upper resistor's body centre, in circuit coordinates.
    return { x: r.left + 48 * v[0] + v[4], y: r.top + 16 * v[3] + v[5] };
  });
  await page.mouse.dblclick(body.x, body.y);
  await page.waitForSelector('.modal', { timeout: 5000 });
  const dialogTitle = await page.textContent('.modal-title');
  check('double-click opens the element editor', /Resistor/.test(dialogTitle ?? ''), dialogTitle ?? '');
  await page.fill('.modal input[type=text]', '2k2');
  await page.click('.modal .dialog-button.primary');
  await page.evaluate(() => window.__sim.step(160));
  const edited = await page.evaluate(() => ({
    dump: window.__sim.sim.dump(),
    texts: window.__sim.drawnTexts(),
  }));
  check('2k2 reached the core as 2200', / 2200\b/.test(edited.dump), '');
  // 10 V across 2.2 kΩ over 1 kΩ: the tap sits at 3.125 V.
  check(
    'the edit moves the node voltage',
    edited.texts.some((s) => /^3\.12[45] V$/.test(s)),
    JSON.stringify(edited.texts),
  );

  // A drag has to reach the core as mouseDown/mouseDrag/mouseUp and come back as a
  // moved element snapped to the grid: this is the gesture every edit starts with.
  const drag = await page.evaluate(() => {
    const sim = window.__sim.sim;
    let index = -1;
    for (let i = 0; i < sim.elementCount(); i++) {
      const info = JSON.parse(sim.elementInfo(i));
      // The upper resistor of the divider: `r 48 0 48 32 0 1000`.
      if (info && info.kind === 'Resistor' && info.x === 48 && info.y === 0) {
        index = i;
        break;
      }
    }
    const v = Array.from(sim.view());
    const rect = document.querySelector('.canvas-wrap canvas').getBoundingClientRect();
    const step = sim.option('grid_size') || 16;
    return {
      index,
      from: { x: rect.left + 48 * v[0] + v[4], y: rect.top + 16 * v[3] + v[5] },
      dx: step * v[0],
      bbox: index < 0 ? null : JSON.parse(sim.elementInfo(index)).bbox,
    };
  });
  await page.mouse.move(drag.from.x, drag.from.y);
  await page.mouse.down();
  await page.mouse.move(drag.from.x + drag.dx, drag.from.y, { steps: 6 });
  await page.mouse.up();
  await page.evaluate(() => window.__sim.step(0));
  const moved = await page.evaluate((i) => window.__sim.elementInfo(i)?.bbox ?? null, drag.index);
  check(
    'dragging an element moves it one grid step',
    moved !== null && drag.bbox !== null && moved[0] === drag.bbox[0] + 16,
    `${JSON.stringify(drag.bbox)} -> ${JSON.stringify(moved)}`,
  );

  // A leaked clip or a frozen frame shows up as "the picture no longer follows the
  // view", so assert the pixels do — hashing the circuit area only.
  const canvasHash = () =>
    page.evaluate(() => {
      const c = document.querySelector('.canvas-wrap canvas');
      const w = c.width;
      const h = Math.floor(c.height * 0.6);
      const d = c.getContext('2d').getImageData(0, 0, w, h).data;
      let count = 0;
      let hash = 2166136261;
      for (let i = 0; i < d.length; i += 4) {
        if (d[i] | d[i + 1] | d[i + 2]) count++;
        hash = Math.imul(hash ^ (d[i] + 3 * d[i + 1] + 7 * d[i + 2]), 16777619) >>> 0;
      }
      return { hash, count };
    });
  const before = await canvasHash();
  await page.evaluate(() => {
    window.__sim.sim.pan(0, 96);
    window.__sim.step(0); // run + draw in this task, so no frame timing is involved
  });
  const after = await canvasHash();
  check(
    'the canvas repaints when the view moves',
    before.hash !== after.hash,
    `hash ${before.hash} -> ${after.hash}, lit ${before.count} -> ${after.count}`,
  );

  fs.mkdirSync(shotDir, { recursive: true });
  await page.screenshot({ path: path.join(shotDir, `smoke-${kind}.png`) });

  // ---- share links ---------------------------------------------------------
  const link = await page.evaluate(() => window.__sim.exportLink());
  check('the share link carries a ?ctz= payload', /\?ctz=/.test(link), link);
  await page.goto(link, { waitUntil: 'load' });
  await page.waitForFunction(() => window.__sim && window.__sim.isReady(), null, { timeout: 20000 });
  await page.evaluate(() => window.__sim.step(120));
  const fromLink = await page.evaluate(() => window.__sim.elementCount());
  check('?ctz= loads the shared circuit', fromLink === 7, `${fromLink} elements`);

  await open('startCircuit=voltdivide.txt');
  const fromStart = await page.evaluate(() => window.__sim.elementCount());
  check('?startCircuit= loads an example', fromStart === 15, `${fromStart} elements`);

  const inline = encodeURIComponent(divider);
  await open(`cct=${inline}`);
  const fromInline = await page.evaluate(() => window.__sim.elementCount());
  check('?cct= loads an inline circuit', fromInline === 7, `${fromInline} elements`);

  // ---- menus ---------------------------------------------------------------
  // The menubar is the only route to most of the core's options, so drive it for
  // real: open the panel, click the row, read the core back.
  const dotsBefore = await page.evaluate(() => window.__sim.optionValue('dots'));
  await page.locator('.menubar .title', { hasText: 'Options' }).click();
  await page.locator('.panel button.row', { hasText: 'Show Current' }).click();
  const dotsAfter = await page.evaluate(() => window.__sim.optionValue('dots'));
  check('the Options menu flips a core option', dotsBefore !== dotsAfter, `dots ${dotsBefore} -> ${dotsAfter}`);

  await page.locator('.menubar .title', { hasText: 'Draw' }).click();
  await page.locator('.panel button.row', { hasText: 'Add Wire' }).click();
  const placing = await page.evaluate(() => window.__sim.sim.mouseMode());
  check('the Draw menu enters placement mode', placing !== 'DragAll', placing);
  await page.locator('.menubar .title', { hasText: 'Draw' }).click();
  await page.locator('.panel button.row', { hasText: 'Drag All' }).click();
  const restored = await page.evaluate(() => window.__sim.sim.mouseMode());
  check('the Draw menu leaves placement mode', restored === 'DragAll', restored);

  await page.locator('.menubar .title', { hasText: 'Circuits' }).click();
  await page.waitForFunction(() => document.querySelectorAll('.panel button.row').length > 100, null, {
    timeout: 15000,
  });
  const circuitRows = await page.locator('.panel button.row').count();
  check('the Circuits menu lists the example circuits', circuitRows > 100, `${circuitRows} rows`);
  await page.locator('.panel button.row').first().click();
  await page.waitForFunction(() => window.__sim.elementCount() > 0, null, { timeout: 10000 });
  await page.evaluate(() => window.__sim.step(120));
  const fromMenu = await page.evaluate(() => window.__sim.elementCount());
  check('a circuit picked from the menu loads', fromMenu > 0, `${fromMenu} elements`);

  check('no console errors', consoleErrors.length === 0, consoleErrors.join(' | '));

  await browser.close();
  server.close();
}

main().catch((err) => fail(err instanceof Error ? (err.stack ?? err.message) : String(err)));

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
    // Full Chrome asks for this on its own; a 404 would show up as a console error.
    if (url.pathname === '/favicon.ico') {
      res.writeHead(204).end();
      return;
    }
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
  // The installed Google Chrome, so `npx playwright install` is not needed.
  const browser = await chromium.launch({ channel: 'chrome' });
  const page = await browser.newPage({ viewport: { width: 1280, height: 860 } });
  // A thrown selector timeout must still close these: the point of the harness is
  // to report a failure, and a live server plus a live browser keep node running
  // long past the failure, so the run hangs instead of ending.
  cleanup = async () => {
    await browser.close();
    server.close();
  };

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
    // `ready` is the back-end; the startup circuit is fetched after it, and
    // arriving late it replaces whatever a check has loaded in the meantime.
    await page.waitForFunction(() => window.__sim.isStarted(), null, { timeout: 20000 });
    await page.waitForTimeout(300);
  };

  await open();

  /** A circuit coordinate as a viewport point, using the core's own view transform. */
  const screenOf = (cx, cy) =>
    page.evaluate(
      ([x, y]) => {
        const v = Array.from(window.__sim.sim.view());
        const r = document.querySelector('.canvas-wrap canvas').getBoundingClientRect();
        return { x: r.left + x * v[0] + v[4], y: r.top + y * v[3] + v[5] };
      },
      [cx, cy],
    );

  const countElements = () => page.evaluate(() => window.__sim.elementCount());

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
  // Every element row carries the same symbol the palette shows for it.
  const drawIcons = await page.evaluate(() => {
    const rows = [...document.querySelectorAll('.panel button.row')];
    return {
      rows: rows.length,
      withIcon: rows.filter((r) => r.querySelector('svg path') !== null).length,
    };
  });
  check(
    'the Draw menu shows an element symbol on its element rows',
    drawIcons.withIcon >= 100,
    `${drawIcons.withIcon} of ${drawIcons.rows} rows have an icon`,
  );
  fs.mkdirSync(shotDir, { recursive: true });
  await page.screenshot({ path: path.join(shotDir, 'smoke-draw-menu.png') });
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
  // Loading a circuit is an async fetch, and the previous one is still on screen
  // while it runs — waiting for "more than zero elements" is satisfied immediately
  // by that one and then races the load that replaces it.
  const beforeMenuPick = await countElements();
  await page.locator('.panel button.row').first().click();
  await page.waitForFunction((before) => window.__sim.elementCount() !== before, beforeMenuPick, {
    timeout: 10000,
  });
  await page.evaluate(() => window.__sim.step(120));
  const fromMenu = await page.evaluate(() => ({ n: window.__sim.elementCount(), name: window.__sim.title() }));
  check(
    'a circuit picked from the menu loads',
    fromMenu.n > 0 && fromMenu.n !== beforeMenuPick,
    `${beforeMenuPick} -> ${fromMenu.n} elements (${fromMenu.name})`,
  );

  // ---- context menu --------------------------------------------------------
  // Back to a circuit whose coordinates are known: the Circuits menu above loaded
  // whatever came first in setuplist.txt.
  await page.evaluate((text) => window.__sim.loadText(text, 'smoke divider'), divider);
  await page.evaluate(() => window.__sim.step(120));

  // On an element: the menu must be about that element, and Delete must reach the core.
  const onResistor = await screenOf(48, 16);
  await page.mouse.click(onResistor.x, onResistor.y, { button: 'right' });
  await page.waitForSelector('.context', { timeout: 5000 });
  await page.locator('.context .row', { hasText: 'Delete' }).click();
  await page.evaluate(() => window.__sim.step(0));
  const afterDelete = await countElements();
  check('the context menu deletes the element it opened on', afterDelete === 6, `${afterDelete} elements`);

  // On empty space: placing an element *here* is what the point of the click is for.
  const emptySpot = await screenOf(20, 60);
  await page.mouse.click(emptySpot.x, emptySpot.y, { button: 'right' });
  await page.waitForSelector('.context', { timeout: 5000 });
  await page.locator('.context .row', { hasText: 'Add Resistor Here' }).click();
  await page.evaluate(() => window.__sim.step(0));
  const afterAdd = await countElements();
  const placedNear = await page.evaluate(() => {
    const sim = window.__sim.sim;
    for (let i = 0; i < sim.elementCount(); i++) {
      const info = JSON.parse(sim.elementInfo(i));
      // Circuit coordinates: the menu's "here" was (20, 60), snapped to the grid.
      if (info.kind === 'Resistor' && Math.abs(info.x - 20) < 24 && Math.abs(info.y - 60) < 24) return true;
    }
    return false;
  });
  check('the context menu places an element at the click point', afterAdd === 7 && placedNear, `${afterAdd} elements`);

  await page.keyboard.press('ControlOrMeta+z');
  await page.evaluate(() => window.__sim.step(0));
  const afterUndo = await countElements();
  check('undo restores what the context menu changed', afterUndo === 6, `${afterUndo} elements`);

  // ---- command palette -----------------------------------------------------
  // `.palette-overlay` is the command palette; the element drawer is `.palette`.
  await page.keyboard.press('ControlOrMeta+k');
  await page.waitForSelector('.palette-overlay', { timeout: 5000 });
  await page.fill('.palette-overlay input', 'voltdivide');
  await page.screenshot({ path: path.join(shotDir, 'smoke-command-palette.png') });
  await page.locator('.palette-overlay .row').first().click();
  await page.waitForFunction(() => window.__sim.elementCount() === 15, null, { timeout: 10000 });
  const fromPalette = await page.evaluate(() => ({ n: window.__sim.elementCount(), name: window.__sim.title() }));
  check(
    'the command palette loads a circuit by name',
    fromPalette.n === 15,
    `${fromPalette.n} elements (${fromPalette.name})`,
  );

  // ---- shortcuts sheet -----------------------------------------------------
  await page.keyboard.press('?');
  await page.waitForSelector('.sheet', { timeout: 5000 });
  const sheetVisible = await page.locator('.sheet').isVisible();
  await page.screenshot({ path: path.join(shotDir, 'smoke-shortcuts.png') });
  await page.keyboard.press('Escape');
  await page.waitForSelector('.sheet', { state: 'detached', timeout: 5000 });
  check('? opens the shortcut sheet and Escape closes it', sheetVisible);

  // ---- marquee selection and batch move ------------------------------------
  // Back to a circuit whose coordinates are known: the palette loaded voltdivide.
  await page.evaluate((text) => window.__sim.loadText(text, 'smoke divider'), divider);
  await page.evaluate(() => window.__sim.step(120));
  await page.evaluate(() => window.__sim.sim.setMouseMode('Select'));
  const marqueeFrom = await screenOf(30, -20);
  const marqueeTo = await screenOf(70, 40);
  await page.mouse.move(marqueeFrom.x, marqueeFrom.y);
  await page.mouse.down();
  await page.mouse.move(marqueeTo.x, marqueeTo.y, { steps: 6 });
  // Mid-drag the frame ends with the rubber band — `COLOR cyan` + `RECT`
  // before `END`, exactly where the original's `CirSim.paintGraph` painted
  // it. The front-end only replays; the band is the core's editor state.
  const band = await page.evaluate(() => Array.from(window.__sim.sim.render(() => 10)).slice(-10));
  check(
    'the rubber band is painted while the marquee is dragged',
    band[0] === 1 && band[1] === 0 && band[2] === 255 && band[3] === 255 && band[4] === 6 && band[9] === 0,
    JSON.stringify(band),
  );
  await page.mouse.up();
  // Gone after release: the tail must no longer be `COLOR cyan` + `RECT` +
  // `END`. (Scanning the whole stream for the number 6 would false-positive —
  // it appears legitimately as a line width or coordinate.)
  const bandGone = await page.evaluate(() => {
    const tail = Array.from(window.__sim.sim.render(() => 10)).slice(-10);
    return !(tail[0] === 1 && tail[2] === 255 && tail[3] === 255 && tail[4] === 6 && tail[9] === 0);
  });
  check('the rubber band disappears when the drag ends', bandGone);
  await page.evaluate(() => window.__sim.step(0));
  const selected = await page.evaluate(() => {
    const sim = window.__sim.sim;
    const out = [];
    for (let i = 0; i < sim.elementCount(); i++) {
      if (JSON.parse(sim.elementInfo(i)).selected) out.push(i);
    }
    return out;
  });
  check('dragging a marquee selects the elements inside it', selected.length >= 2, `${selected.length} selected`);

  const beforeMove = await page.evaluate(
    (indexes) => indexes.map((i) => JSON.parse(window.__sim.sim.elementInfo(i)).bbox),
    selected,
  );
  // A drag that starts on an element that is already selected moves the group,
  // not just the one under the pointer.
  const grab = await screenOf(48, 16);
  await page.mouse.move(grab.x, grab.y);
  await page.mouse.down();
  await page.mouse.move(grab.x + 16 * (await page.evaluate(() => window.__sim.sim.view()[0])), grab.y, {
    steps: 6,
  });
  await page.mouse.up();
  await page.evaluate(() => window.__sim.step(0));
  const afterMove = await page.evaluate(
    (indexes) => indexes.map((i) => JSON.parse(window.__sim.sim.elementInfo(i)).bbox),
    selected,
  );
  const allMoved = beforeMove.every((box, i) => afterMove[i][0] === box[0] + 16);
  check(
    'dragging a selected element moves the whole selection one grid step',
    beforeMove.length >= 2 && allMoved,
    `${JSON.stringify(beforeMove)} -> ${JSON.stringify(afterMove)}`,
  );
  await page.evaluate(() => window.__sim.sim.setMouseMode('DragAll'));

  // ---- element palette -----------------------------------------------------
  await page.locator('.topbar button', { hasText: 'Elements' }).click();
  await page.waitForSelector('.palette .list', { timeout: 5000 });
  await page.fill('.palette .search input', 'volt');
  const paletteHits = await page.locator('.palette .row').count();
  await page.screenshot({ path: path.join(shotDir, 'smoke-element-palette.png') });
  check('the element palette searches the catalogue', paletteHits > 0 && paletteHits < 20, `${paletteHits} rows`);

  // Picking arms placement; creating an element is a drag, as in the original —
  // a release on the spot it was pressed leaves a zero-sized element, which the
  // core discards (`creation_failed`).
  await page.fill('.palette .search input', 'resistor');
  await page.locator('.palette .row').first().click();
  const armed = await page.evaluate(() => window.__sim.sim.mouseMode());
  const beforePlace = await countElements();
  const placeAt = await screenOf(120, 60);
  const oneGrid = await page.evaluate(() => (window.__sim.sim.option('grid_size') || 16) * window.__sim.sim.view()[0]);
  await page.mouse.move(placeAt.x, placeAt.y);
  await page.mouse.down();
  await page.mouse.move(placeAt.x + oneGrid, placeAt.y, { steps: 5 });
  await page.mouse.up();
  await page.evaluate(() => window.__sim.step(0));
  const afterPlace = await countElements();
  check(
    'the palette arms placement and a drag on the canvas places the element',
    armed === 'AddElm' && afterPlace === beforePlace + 1,
    `${armed}, ${beforePlace} -> ${afterPlace} elements`,
  );
  await page.keyboard.press('Escape');
  await page.locator('.topbar button', { hasText: 'Elements' }).click();
  const paletteClosed = await page.locator('.palette').count();
  check('the palette closes again', paletteClosed === 0);

  // ---- chart panel ---------------------------------------------------------
  // `capac.txt` is a 40 Hz RC circuit with two `o` scope lines, so the dock must
  // appear with one chart carrying two plots and a real waveform.
  await page.evaluate(() => window.__sim.loadCircuit('capac.txt'));
  await page.waitForSelector('.dock .chart', { timeout: 10000 });
  // The chart's first frame can be drawn before the dock has its final width
  // (414 px against a settled 1262 here), and the next frame's layout resizes —
  // and so clears — the ring. Filling it before then leaves a trace only as wide
  // as whatever the frames after the resize managed to add.
  await page.waitForFunction(
    () => {
      const canvas = document.querySelector('.dock .chart canvas');
      const info = JSON.parse(window.__sim.sim.scopeInfo(0));
      return canvas !== null && info !== null && info.rect[2] === Math.floor(canvas.clientWidth);
    },
    null,
    { timeout: 10000 },
  );
  // Run long enough that the ring is full: with only a fraction of a window of
  // simulation the left of the plot is the unwritten part of the buffer, which
  // reads as zero — and a crosshair there would be measuring nothing. The core is
  // driven directly here because a frame budget advances the simulation by only a
  // millisecond or so, and this needs a second of it.
  await page.evaluate(() => {
    const sim = window.__sim.sim;
    let guard = 0;
    while (sim.time() < 1.0 && guard++ < 200) sim.run(500);
    window.__sim.step(0);
  });

  const charts = await page.evaluate(() => {
    const chart = document.querySelector('.dock .chart');
    const canvas = chart.querySelector('canvas');
    const d = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data;
    let traces = 0;
    for (let i = 0; i < d.length; i += 4) {
      const r = d[i];
      const g = d[i + 1];
      const b = d[i + 2];
      // The plot colours: the ring's red and green traces, by hue rather than
      // exact match, because a one-pixel stroke is antialiased.
      if ((r > 120 && r > g + 60 && r > b + 60) || (g > 120 && g > r + 60 && g > b + 60)) traces++;
    }
    return {
      count: document.querySelectorAll('.dock .chart').length,
      legend: chart.querySelectorAll('.legend .entry').length,
      size: [canvas.width, canvas.height],
      tracePixels: traces,
      labels: Array.from(chart.querySelectorAll('.legend .entry')).map((e) => e.textContent.trim()),
    };
  });
  check('a circuit with scopes fills the chart dock', charts.count === 1, `${charts.count} charts`);
  check(
    'the chart draws its traces',
    charts.tracePixels > 30 && charts.legend === 2,
    `${charts.legend} plots, ${charts.tracePixels} trace pixels in ${charts.size[0]}x${charts.size[1]}`,
  );

  // The trace has to read as one continuous line. Each ring column is a min/max
  // pair, and a column can hold a single sample — which draws nothing at all if
  // the drawing is "one vertical stroke per column" without connecting them. Count
  // runs of plot pixels that have no trace colour in them.
  const continuity = await page.evaluate(() => {
    const canvas = document.querySelector('.dock .chart canvas');
    const img = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data;
    let gapRuns = 0;
    let run = 0;
    let worst = 0;
    for (let x = 0; x < canvas.width; x++) {
      let lit = 0;
      for (let y = 0; y < canvas.height; y++) {
        const i = (y * canvas.width + x) * 4;
        const r = img[i];
        const g = img[i + 1];
        const b = img[i + 2];
        if ((r > 90 && r > g + 40 && r > b + 40) || (g > 90 && g > r + 40 && g > b + 40)) lit++;
      }
      if (lit === 0) run++;
      else {
        if (run >= 2) {
          gapRuns++;
          worst = Math.max(worst, run);
        }
        run = 0;
      }
    }
    return { gapRuns, worst };
  });
  check(
    'the trace is drawn as a continuous line, not a dashed one',
    continuity.gapRuns === 0,
    `${continuity.gapRuns} gaps, widest ${continuity.worst}px`,
  );
  fs.mkdirSync(shotDir, { recursive: true });
  await page.screenshot({ path: path.join(shotDir, 'smoke-charts.png') });

  // The crosshair read-out: the time and the value at the cursor.
  const legendValues = await page.evaluate(() =>
    Array.from(document.querySelectorAll('.dock .chart .legend .entry b')).map((e) => e.textContent.trim()),
  );
  check(
    'the chart header reads live values, not the buffer’s zeroes',
    legendValues.length === 2 && legendValues.every((v) => !/^0\.000/.test(v)),
    JSON.stringify(legendValues),
  );

  const box = await page.locator('.dock .chart canvas').boundingBox();
  await page.mouse.move(box.x + box.width * 0.4, box.y + box.height / 2);
  await page.waitForTimeout(120);
  const readout = (await page.locator('.dock .chart .cursor').textContent()) ?? '';
  const readTime = /t = ([-\d.]+) (µs|ms|s)/.exec(readout);
  const seconds = readTime === null ? NaN : Number(readTime[1]) * (readTime[2] === 'ms' ? 1e-3 : readTime[2] === 'µs' ? 1e-6 : 1);
  const simTime = await page.evaluate(() => window.__sim.sim.time());
  // The right edge of the plot is "now", and the ring covers a fraction of a second
  // at this timebase, so the cursor must land just behind the current time — not in
  // some other decade, which is what reading the adaptive timestep produced.
  check(
    'the crosshair reports a time just behind the current one, and a value',
    seconds > 0 && seconds <= simTime + 1e-9 && seconds > simTime - 0.5 && /[-\d.]+ [VmA]/.test(readout),
    `${readout.trim()} (sim at ${simTime.toFixed(4)}s)`,
  );

  // The wheel changes the timebase, which is the original's only time-axis zoom.
  const speedBefore = await page.evaluate(() => JSON.parse(window.__sim.sim.scopeInfo(0)).speed);
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.wheel(0, -120);
  await page.waitForTimeout(80);
  const speedAfter = await page.evaluate(() => JSON.parse(window.__sim.sim.scopeInfo(0)).speed);
  check(
    'the wheel doubles the scope timebase',
    speedAfter === speedBefore * 2,
    `speed ${speedBefore} -> ${speedAfter}`,
  );

  // ---- spectrum ------------------------------------------------------------
  // Switch the view through the settings panel, then check the numbers the core
  // hands back: `capac.txt` is a 40 Hz source, so its capacitor voltage's spectrum
  // must peak at 40 Hz, give or take one bin.
  await page.evaluate(() => window.__sim.sim.setScopeSpeed(0, 64));
  await page.locator('.dock .chart .gear').click();
  await page.waitForSelector('.modal', { timeout: 5000 });
  // Anchored: "Log Spectrum" would match a substring search too.
  await page.locator('.modal label.edit-row', { hasText: /^\s*Spectrum\s*$/ }).locator('input').check();
  await page.locator('.modal .dialog-button').click();
  await page.waitForSelector('.modal', { state: 'detached', timeout: 5000 });
  await page.evaluate(() => {
    const sim = window.__sim.sim;
    let guard = 0;
    while (sim.time() < 1.6 && guard++ < 200) sim.run(500);
    window.__sim.step(0);
  });

  const spectrum = await page.evaluate(() => {
    const sim = window.__sim.sim;
    const info = JSON.parse(sim.scopeSpectrumInfo(0, 0));
    const magnitudes = Array.from(sim.scopeSpectrum(0, 0));
    let peak = 0;
    for (let i = 1; i < magnitudes.length; i++) {
      if ((magnitudes[i] ?? 0) > (magnitudes[peak] ?? 0)) peak = i;
    }
    return {
      info,
      bins: magnitudes.length,
      peakHz: peak * (info?.binHz ?? 0),
      showFft: JSON.parse(sim.scopeInfo(0)).showFft,
      visible: JSON.parse(sim.scopeVisiblePlots(0)),
    };
  });
  check(
    'the spectrum view reports a frequency axis',
    spectrum.showFft === true && spectrum.bins > 8 && spectrum.info !== null,
    `${spectrum.bins} bins, binHz ${spectrum.info?.binHz?.toFixed(3)}, nyquist ${spectrum.info?.nyquistHz?.toFixed(0)} Hz`,
  );
  check(
    'the spectrum peaks at the source frequency',
    Math.abs(spectrum.peakHz - 40) < 5,
    `peak at ${spectrum.peakHz.toFixed(1)} Hz (source is 40 Hz)`,
  );
  check(
    'the core reports which plots are visible',
    Array.isArray(spectrum.visible) && spectrum.visible.length === 2,
    JSON.stringify(spectrum.visible),
  );
  await page.screenshot({ path: path.join(shotDir, 'smoke-spectrum.png') });

  // ---- X-Y -----------------------------------------------------------------
  const grid = await page.evaluate(() => {
    const sim = window.__sim.sim;
    const geo = JSON.parse(sim.scopeGridInfo(0));
    const picked = sim.scopePickPlot(0, 100, 20);
    return { geo, picked };
  });
  check(
    'the grid geometry and plot picking come from the core',
    typeof grid.geo?.max === 'number' && grid.picked >= 0,
    JSON.stringify(grid),
  );

  await page.evaluate(() => window.__sim.sim.setScopeDisplay(0, 'xy'));
  await page.evaluate(() => {
    const sim = window.__sim.sim;
    let guard = 0;
    while (sim.time() < 2.0 && guard++ < 200) sim.run(500);
    window.__sim.step(0);
  });
  const xy = await page.evaluate(() => {
    const sim = window.__sim.sim;
    const info = JSON.parse(sim.scopeXyInfo(0));
    const points = Array.from(sim.scopeXyData(0));
    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;
    let finite = true;
    for (let i = 0; i + 1 < points.length; i += 2) {
      const x = points[i];
      const y = points[i + 1];
      if (!Number.isFinite(x) || !Number.isFinite(y)) finite = false;
      minX = Math.min(minX, x);
      maxX = Math.max(maxX, x);
      minY = Math.min(minY, y);
      maxY = Math.max(maxY, y);
    }
    return { info, pairs: points.length / 2, spanX: maxX - minX, spanY: maxY - minY, finite };
  });
  check(
    'the X-Y view accumulates a locus on both axes',
    xy.pairs > 100 && xy.finite && xy.spanX > 0 && xy.spanY > 0,
    `${xy.pairs} pairs, span ${xy.spanX.toFixed(3)} x ${xy.spanY.toFixed(3)}, scales ${xy.info?.scaleX} x ${xy.info?.scaleY}`,
  );
  await page.screenshot({ path: path.join(shotDir, 'smoke-xy.png') });
  await page.evaluate(() => window.__sim.sim.setScopeDisplay(0, 'time'));

  // The caption is a read-out: one line, scrolling when it does not fit, and the
  // settings button stays out of the scroller and stays legible.
  // One line (~32px with the button padding) that scrolls rather than reflowing:
  // a wrapped caption is ~50px and makes the whole dock row jump as values change.
  await page.setViewportSize({ width: 900, height: 700 });
  await page.waitForTimeout(150);
  const caption = await page.evaluate(() => {
    const figure = document.querySelector('.dock .chart');
    const head = figure.querySelector('.headline');
    const style = getComputedStyle(head);
    const gear = figure.querySelector('.gear svg');
    return {
      height: Math.round(figure.querySelector('figcaption').getBoundingClientRect().height),
      wrap: style.flexWrap,
      overflow: style.overflowX,
      gearWidth: Math.round(gear.getBoundingClientRect().width),
    };
  });
  check(
    'the read-out stays on one line and scrolls instead of wrapping',
    caption.height < 40 && caption.wrap === 'nowrap' && caption.overflow === 'auto',
    `caption ${caption.height}px, wrap ${caption.wrap}, overflow-x ${caption.overflow}`,
  );
  check('the settings icon is legible', caption.gearWidth >= 12, `${caption.gearWidth}px`);
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.waitForTimeout(150);

  // Collapsing gives the circuit its height back.
  const heightOpen = await page.evaluate(() => document.querySelector('.canvas-wrap canvas').clientHeight);
  await page.locator('.dock .twist').click();
  await page.waitForTimeout(120);
  const heightClosed = await page.evaluate(() => document.querySelector('.canvas-wrap canvas').clientHeight);
  check(
    'collapsing the dock gives the circuit the space back',
    heightClosed > heightOpen,
    `${heightOpen} -> ${heightClosed} px`,
  );
  await page.locator('.dock .twist').click();

  // The gear opens the scope's properties, and a checkbox still reaches the core.
  await page.locator('.dock .chart .gear').click();
  await page.waitForSelector('.modal', { timeout: 5000 });
  const settingsTitle = await page.textContent('.modal-title');
  check('the gear opens Scope Properties', /Scope Properties/.test(settingsTitle ?? ''), settingsTitle ?? '');
  const dutyRow = page.locator('.modal label.edit-row', { hasText: 'Show Duty Cycle' }).locator('input');
  await dutyRow.check();
  const flagged = await page.evaluate(() => JSON.parse(window.__sim.sim.scopeInfo(0)));
  check('a settings checkbox reaches the core as a flag bit', (flagged.flags & 32768) !== 0, `flags=${flagged.flags}`);
  await page.locator('.modal .dialog-button').click();
  await page.waitForSelector('.modal', { state: 'detached', timeout: 5000 });

  // ---- URL switches and the language switch --------------------------------
  await open('hideInfoBox=1');
  const readoutHidden = await page.locator('[data-testid="readout"]').count();
  check('?hideInfoBox=1 hides the read-out', readoutHidden === 0);

  await open();
  const firstTitle = async () => (await page.locator('.menubar .title').first().textContent())?.trim() ?? '';
  const pickLang = (code) => page.selectOption('.topbar select.lang', code);
  const langBefore = await firstTitle();

  await pickLang('zh');
  const langAfter = await firstTitle();
  check(
    'the language switch relabels the menus',
    langBefore !== langAfter && langAfter === '文件',
    `${langBefore} -> ${langAfter}`,
  );

  // In Chinese the example list is translated wholesale: all 330 rows carry a
  // Chinese name, so any ASCII-only row is a hole in `circuit-zh.ts`.
  await page.locator('.menubar .title', { hasText: '电路' }).click();
  await page.waitForFunction(() => document.querySelectorAll('.panel button.row').length > 300, null, {
    timeout: 15000,
  });
  const zhRows = await page.$$eval('.panel button.row', (els) => els.map((e) => e.textContent.trim()));
  check(
    'the Circuits menu lists every example in Chinese',
    zhRows.includes('欧姆定律') && zhRows.every((r) => /[^\x00-\x7F]/.test(r)),
    `${zhRows.length} rows`,
  );
  const beforeZhPick = await countElements();
  await page.locator('.panel button.row', { hasText: '欧姆定律' }).click();
  await page.waitForFunction((before) => window.__sim.elementCount() !== before, beforeZhPick, {
    timeout: 10000,
  });
  const zhPanel = await page.evaluate(() => ({
    name: document.querySelector('.inspector .name')?.textContent?.trim() ?? '',
    desc: document.querySelector('.inspector .desc')?.textContent?.trim() ?? '',
  }));
  check(
    'an example circuit loads with its Chinese description',
    zhPanel.name === '欧姆定律' && zhPanel.desc.includes('U=I·R'),
    `${zhPanel.name} / ${zhPanel.desc}`,
  );

  await pickLang('fr');
  check('the language switch reaches French', (await firstTitle()) === 'Fichier', await firstTitle());
  await pickLang('ru');
  check('the language switch reaches Russian', (await firstTitle()) === 'Файл', await firstTitle());

  // The `?lang=` URL switch beats the stored preference (currently `ru`)...
  await open('lang=zh');
  check('?lang= wins over the stored preference', (await firstTitle()) === '文件', await firstTitle());
  // ...and a language without circuit translations falls back cleanly: English
  // names, and no description block at all.
  await open('lang=fr');
  const frFallback = await page.evaluate(() => ({
    desc: document.querySelectorAll('.inspector .desc').length,
    name: document.querySelector('.inspector .name')?.textContent?.trim() ?? '',
  }));
  check(
    'French falls back to English circuit names with no description',
    frFallback.desc === 0 && frFallback.name === "LRC Circuit",
    JSON.stringify(frFallback),
  );
  // Leave the stored preference at English for the checks below.
  await pickLang('en');
  const langBack = await firstTitle();
  check('the language switch goes back', langBack === langBefore, `${langBack}`);

  // ---- scope arrangement ---------------------------------------------------
  // `allpass1.txt` has two scope lines in the same column, so the dock stacks them
  // in one card; Unstack All spreads them out and Stack All puts them back.
  await page.evaluate(() => window.__sim.loadCircuit('allpass1.txt'));
  await page.waitForFunction(() => document.querySelectorAll('.dock .chart').length === 2, null, {
    timeout: 10000,
  });
  await page.evaluate(() => {
    const sim = window.__sim.sim;
    let guard = 0;
    while (sim.time() < 0.3 && guard++ < 200) sim.run(500);
    window.__sim.step(0);
  });
  const stacked = await page.evaluate(() => ({
    groups: document.querySelectorAll('.dock .charts > .group').length,
    charts: document.querySelectorAll('.dock .group .chart').length,
    stackedGroups: document.querySelectorAll('.dock .group.stacked').length,
  }));
  check(
    'scopes sharing a column are stacked in one card',
    stacked.groups === 1 && stacked.charts === 2 && stacked.stackedGroups === 1,
    JSON.stringify(stacked),
  );

  await page.locator('.menubar .title', { hasText: 'Scopes' }).click();
  await page.locator('.panel button.row', { hasText: /^\s*Unstack All\s*$/ }).click();
  await page.waitForFunction(() => document.querySelectorAll('.dock .charts > .group').length === 2, null, {
    timeout: 5000,
  });
  const unstacked = await page.evaluate(() => ({
    groups: document.querySelectorAll('.dock .charts > .group').length,
    positions: [0, 1].map((i) => JSON.parse(window.__sim.sim.scopeInfo(i)).position),
  }));
  check(
    'Unstack All gives every scope its own column',
    unstacked.groups === 2 && unstacked.positions.join(',') === '0,1',
    JSON.stringify(unstacked),
  );

  await page.locator('.menubar .title', { hasText: 'Scopes' }).click();
  // Anchored: "Unstack All" contains "Stack All".
  await page.locator('.panel button.row', { hasText: /^\s*Stack All\s*$/ }).click();
  await page.waitForFunction(() => document.querySelectorAll('.dock .group.stacked').length === 1, null, {
    timeout: 5000,
  });
  const restacked = await page.evaluate(() => [0, 1].map((i) => JSON.parse(window.__sim.sim.scopeInfo(i)).position));
  check('Stack All puts them back in one column', restacked.join(',') === '0,0', JSON.stringify(restacked));

  await page.locator('.menubar .title', { hasText: 'Scopes' }).click();
  await page.locator('.panel button.row', { hasText: /^\s*Combine All\s*$/ }).click();
  await page.waitForFunction(() => document.querySelectorAll('.dock .chart').length === 1, null, {
    timeout: 5000,
  });
  const combined = await page.evaluate(() => ({
    count: window.__sim.sim.scopeCount(),
    plots: JSON.parse(window.__sim.sim.scopeInfo(0)).plotCount,
  }));
  check(
    'Combine All merges every scope into one chart',
    combined.count === 1 && combined.plots >= 2,
    JSON.stringify(combined),
  );

  await page.locator('.menubar .title', { hasText: 'Scopes' }).click();
  await page.locator('.panel button.row', { hasText: /^\s*Separate All\s*$/ }).click();
  await page.waitForFunction(() => document.querySelectorAll('.dock .chart').length === 2, null, {
    timeout: 5000,
  });
  const separated = await page.evaluate(() => ({
    count: window.__sim.sim.scopeCount(),
    positions: [0, 1].map((i) => JSON.parse(window.__sim.sim.scopeInfo(i)).position),
  }));
  check(
    'Separate All splits the combined scope back into separate charts',
    separated.count === 2 && separated.positions.join(',') === '0,1',
    JSON.stringify(separated),
  );

  // ---- probe panel ---------------------------------------------------------
  // `inv-osc.txt` has both a probe (`p 192 208 192 272`) and a scope, which is the
  // combination the panel exists for: a value the canvas only paints, in a list.
  await page.evaluate(() => window.__sim.loadCircuit('inv-osc.txt'));
  await page.waitForFunction(() => document.querySelectorAll('.probes li').length >= 1, null, {
    timeout: 10000,
  });
  await page.evaluate(() => {
    const sim = window.__sim.sim;
    let guard = 0;
    while (sim.time() < 0.05 && guard++ < 200) sim.run(200);
    window.__sim.step(0);
  });

  const probe = await page.evaluate(() => {
    const sim = window.__sim.sim;
    let index = -1;
    for (let i = 0; i < sim.elementCount(); i++) {
      if (JSON.parse(sim.elementInfo(i)).kind === 'Probe') index = i;
    }
    const info = index < 0 ? null : JSON.parse(sim.measurementInfo(index));
    return {
      index,
      info,
      rows: document.querySelectorAll('.probes li').length,
      shown: document.querySelector('[data-testid="probe-value"]')?.textContent?.trim() ?? '',
    };
  });
  check(
    'the probe panel lists the measuring element',
    probe.rows === 1 && probe.info !== null && probe.info.kind === 'Probe',
    `${probe.rows} rows, ${JSON.stringify(probe.info?.kind)}`,
  );
  check(
    'the panel shows the probe’s live reading',
    /[-\d.]+ ?(V|mV|µV)/.test(probe.shown) && probe.shown === probe.info.rows[0].text,
    `"${probe.shown}" vs core "${probe.info?.rows?.[0]?.text}"`,
  );

  // Clicking a row points the schematic at the element it is describing.
  await page.locator('.probes .entry').first().click();
  await page.evaluate(() => window.__sim.step(0));
  const probeSelected = await page.evaluate(
    (i) => JSON.parse(window.__sim.sim.elementInfo(i)).selected,
    probe.index,
  );
  check('clicking a probe selects that element in the circuit', probeSelected === true, `index ${probe.index}`);

  // ---- switch hit areas ----------------------------------------------------
  // `3way.txt`'s first switch is an SPDT: its lever swings to one of two poles, and
  // the original's clickable rectangle spans from the lead to *both* poles. The
  // port used the SPST rectangle, which stopped at the first pole, so the lower
  // half of the lever's travel did nothing when clicked.
  await page.evaluate(() => window.__sim.loadCircuit('3way.txt'));
  // Wait for the new circuit itself, not for "some elements": the previous one
  // has elements too, and a click placed against its view misses the switch.
  await page.waitForFunction(
    () => {
      const sim = window.__sim.sim;
      for (let i = 0; i < sim.elementCount(); i++) {
        if (JSON.parse(sim.elementInfo(i)).kind === 'Switch2') return true;
      }
      return false;
    },
    null,
    { timeout: 10000 },
  );
  await page.evaluate(() => window.__sim.step(120));
  const spdt = await page.evaluate(() => {
    const sim = window.__sim.sim;
    for (let i = 0; i < sim.elementCount(); i++) {
      const info = JSON.parse(sim.elementInfo(i));
      if (info.kind === 'Switch2') return { index: i, posts: info.posts, dump: sim.dump() };
    }
    return null;
  });
  check('the example has an SPDT switch to click', spdt !== null, JSON.stringify(spdt?.posts));
  // A point past the middle of the lever's travel to the lower throw: below the
  // upper path, and outside the rectangle the SPST formula produced. Not too near
  // the corner of the rectangle — at 0.65 the hit landed within pixels of its
  // edge and the check flaked.
  const lever = {
    x: Math.round(spdt.posts[0][0] + 0.55 * (spdt.posts[2][0] - spdt.posts[0][0])),
    y: Math.round(spdt.posts[0][1] + 0.55 * (spdt.posts[2][1] - spdt.posts[0][1])),
  };
  const leverPoint = await screenOf(lever.x, lever.y);
  await page.mouse.click(leverPoint.x, leverPoint.y);
  await page.evaluate(() => window.__sim.step(0));
  const flipped = await page.evaluate((i) => ({
    dump: window.__sim.sim.dump(),
    rect: JSON.parse(window.__sim.sim.elementInfo(i)).switchRect,
  }), spdt.index);
  check(
    'clicking the lever where it swings to toggles the SPDT switch',
    flipped.dump !== spdt.dump,
    `clicked (${lever.x},${lever.y}) inside ${JSON.stringify(flipped.rect)}`,
  );

  // A push switch is closed only while the mouse button holds it: the original
  // remembered it on mouse-down (`heldSwitchElm`) and let it spring back on
  // mouse-up, wherever the pointer had got to by then. The port once left it
  // closed until a second click.
  const pushSwitch =
    '$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005\n' +
    'v 0 64 0 0 0 0 40 10 0 0 0.5\n' +
    'g 0 64 0 80 0\n' +
    'w 0 0 32 0 0\n' +
    's 32 0 32 32 0 1 true\n' +
    'r 32 32 0 32 0 1000\n';
  await page.evaluate((text) => window.__sim.loadText(text, 'push-switch'), pushSwitch);
  await page.waitForFunction(() => window.__sim.elementCount() === 5, null, { timeout: 10000 });
  await page.evaluate(() => window.__sim.step(0));
  const pushRect = await page.evaluate(() => {
    const sim = window.__sim.sim;
    for (let i = 0; i < sim.elementCount(); i++) {
      const info = JSON.parse(sim.elementInfo(i));
      if (info.kind === 'Switch') return info.switchRect;
    }
    return null;
  });
  const pushPoint = await screenOf(pushRect[0] + pushRect[2] / 2, pushRect[1] + pushRect[3] / 2);
  const pushState = () => page.evaluate(() => window.__sim.sim.dump().match(/^s 32 0 32 32 0 (\d) true$/m)?.[1]);
  await page.mouse.move(pushPoint.x, pushPoint.y);
  await page.mouse.down();
  const whileHeld = await pushState();
  await page.mouse.move(pushPoint.x + 120, pushPoint.y + 40);
  await page.mouse.up();
  const afterRelease = await pushState();
  check(
    'a push switch is closed while held and springs open on release',
    whileHeld === '0' && afterRelease === '1',
    `position while held ${whileHeld}, after release ${afterRelease} (0 = closed)`,
  );

  // ---- Arduino serial console ----------------------------------------------
  // The console only exists in this front-end, and it is the only way to see what
  // a sketch prints. Start from a bare board, upload the sketch the core's own
  // end-to-end test uses (real avr-gcc output, in the core's fixtures), run, and
  // read the console.
  const unoCircuit =
    '$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005\n' +
    '217 0 0 176 240 0 80 0 -\n';
  await page.evaluate((text) => window.__sim.loadText(text, 'uno-serial'), unoCircuit);
  await page.waitForFunction(() => document.querySelectorAll('[data-testid="serial-out"]').length === 1, null, {
    timeout: 10000,
  });
  const bare = await page.evaluate(() => ({
    // The board is identified by kind, so the panel shows even before upload.
    boards: window.__sim.elementCount(),
    out: document.querySelector('[data-testid="serial-out"]').textContent,
  }));
  check('a bare board still gets a console panel', bare.boards === 1 && bare.out === '', `${bare.boards} elements, "${bare.out}"`);

  await page.setInputFiles(
    '[data-testid="serial-upload"]',
    path.join(webRoot, '..', 'crates', 'circuit-core', 'tests', 'fixtures', 'serial_uno.hex'),
  );
  await page.waitForFunction(
    () => (document.querySelector('.console .firmware')?.textContent ?? '').includes('bytes'),
    null,
    { timeout: 10000 },
  );
  // 9600 baud is 1672 cycles a bit, so the banner needs ~285k cycles: at the
  // default 80 cycles a timestep that is ~3600 timesteps. Run those in the
  // background, then render one frame — the panel drains the whole lot at once.
  await page.evaluate(() => window.__sim.sim.run(4000));
  await page.evaluate(() => window.__sim.step(0));
  const printed = await page.evaluate(() => document.querySelector('[data-testid="serial-out"]').textContent);
  check(
    'the console shows what the uploaded sketch printed',
    printed.includes('Hello, circuit!'),
    JSON.stringify(printed.slice(0, 60)),
  );

  // Typing a line hands it to the sketch, where the echo loop reads it back.
  await page.fill('[data-testid="serial-input"]', 'ping');
  await page.press('[data-testid="serial-input"]', 'Enter');
  // Five bytes back out, a frame each: ~1050 timesteps, so double it.
  await page.evaluate(() => window.__sim.sim.run(2200));
  await page.evaluate(() => window.__sim.step(0));
  const echoed = await page.evaluate(() => document.querySelector('[data-testid="serial-out"]').textContent);
  check('the sketch echoes a line typed into the console', echoed.includes('ping'), JSON.stringify(echoed.slice(-40)));

  // ---- ESP32-C3 board: .bin upload and its console ----------------------------
  // The same panel, the other board: a bare ESP32-C3-DevKitM-1, the application
  // image of the core's `io` end-to-end sketch (real arduino-cli output), and a
  // run long enough to boot. 80_000 ticks a timestep is half a millisecond of
  // firmware, so the sketch's "boots=1" (printed about 200 ms in, after NVS) needs
  // ~400 timesteps; run 600.
  const espCircuit =
    '$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005\n' +
    '231 0 0 144 256 0 80000 -\n';
  await page.evaluate((text) => window.__sim.loadText(text, 'esp32-serial'), espCircuit);
  // The Uno's panel is still up from the section above, in the same slot (one
  // element each), so wait for the panel to name the new board rather than for
  // a panel to exist.
  const espPanel = await page
    .waitForFunction(
      () =>
        document.querySelectorAll('[data-testid="serial-out"]').length === 1 &&
        (document.querySelector('.console .title')?.textContent ?? '').includes('ESP32-C3'),
      null,
      { timeout: 10000 },
    )
    .then(() => true, () => false);
  const espTitle = await page.evaluate(() => document.querySelector('.console .title')?.textContent ?? '');
  const espLog = await page.evaluate(() => document.querySelector('[data-testid="serial-out"]').textContent);
  check(
    "an ESP32-C3 board gets its own console panel, without the Uno's log",
    espPanel && espLog === '',
    `${JSON.stringify(espTitle)}, log ${JSON.stringify(espLog.slice(0, 40))}`,
  );
  await page.setInputFiles(
    '[data-testid="serial-upload"]',
    path.join(webRoot, '..', 'crates', 'circuit-core', 'tests', 'fixtures', 'esp32c3', 'io.bin'),
  );
  await page.waitForFunction(
    () => (document.querySelector('.console .firmware')?.textContent ?? '').includes('KiB'),
    null,
    { timeout: 10000 },
  );
  await page.evaluate(() => window.__sim.sim.run(600));
  await page.evaluate(() => window.__sim.step(0));
  const espBooted = await page.evaluate(() => document.querySelector('[data-testid="serial-out"]').textContent);
  check('the ESP32-C3 console shows what the uploaded .bin printed', espBooted.includes('boots=1'), JSON.stringify(espBooted.slice(0, 60)));

  // The sketch echoes each byte it reads as "echo=<byte>"; 50 ms covers the
  // 10 ms loop and the frames at 115200 baud many times over.
  await page.fill('[data-testid="serial-input"]', 'hi');
  await page.press('[data-testid="serial-input"]', 'Enter');
  await page.evaluate(() => window.__sim.sim.run(100));
  await page.evaluate(() => window.__sim.step(0));
  const espEchoed = await page.evaluate(() => document.querySelector('[data-testid="serial-out"]').textContent);
  check(
    'the ESP32-C3 sketch reads what is typed into the console',
    espEchoed.includes('echo=h\necho=i'),
    JSON.stringify(espEchoed.slice(-40)),
  );

  // ---- Raspberry Pi Pico: .uf2/.bin upload and its console --------------------
  // The third board: a bare Pico at half a millisecond of firmware a timestep,
  // the core's `serial` end-to-end sketch uploaded as its raw .bin (the upload
  // accepts .uf2 too), and a run long enough to boot and print the greeting
  // and the float results on UART0 (Serial1).
  const picoCircuit =
    '$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005\n' + '240 0 0 160 336 0 500000 -\n';
  await page.evaluate((text) => window.__sim.loadText(text, 'pico-serial'), picoCircuit);
  const picoPanel = await page
    .waitForFunction(
      () =>
        document.querySelectorAll('[data-testid="serial-out"]').length === 1 &&
        (document.querySelector('.console .title')?.textContent ?? '').includes('Raspberry Pi Pico'),
      null,
      { timeout: 10000 },
    )
    .then(() => true, () => false);
  const picoAccept = await page.evaluate(
    () => document.querySelector('[data-testid="serial-upload"]')?.getAttribute('accept') ?? '',
  );
  check('a Pico board gets its own console panel that takes .uf2', picoPanel && picoAccept === '.uf2,.bin', picoAccept);
  await page.setInputFiles(
    '[data-testid="serial-upload"]',
    path.join(webRoot, '..', 'crates', 'circuit-core', 'tests', 'fixtures', 'rp2040', 'serial.bin'),
  );
  await page.waitForFunction(
    () => (document.querySelector('.console .firmware')?.textContent ?? '').includes('KiB'),
    null,
    { timeout: 10000 },
  );
  await page.evaluate(() => window.__sim.sim.run(300));
  await page.evaluate(() => window.__sim.step(0));
  const picoOut = await page.evaluate(() => document.querySelector('[data-testid="serial-out"]').textContent);
  check(
    'the Pico console shows what the uploaded firmware printed',
    picoOut.startsWith('hello from pico\nsqrtf=1.414214'),
    JSON.stringify(picoOut.slice(0, 60)),
  );
  await page.fill('[data-testid="serial-input"]', 'hi');
  await page.press('[data-testid="serial-input"]', 'Enter');
  await page.evaluate(() => window.__sim.sim.run(100));
  await page.evaluate(() => window.__sim.step(0));
  const picoEchoed = await page.evaluate(() => document.querySelector('[data-testid="serial-out"]').textContent);
  check(
    'the Pico sketch reads what is typed into the console',
    picoEchoed.includes('echo=h\necho=i'),
    JSON.stringify(picoEchoed.slice(-40)),
  );

  // Opening a circuit without a board removes the panel. Its log element goes with
  // it, and the per-frame autoscroll once read `scrollHeight` off the null that
  // `bind:this` leaves behind — every frame after the switch threw, and the page
  // showed "the simulator core crashed". Real frames have to run for it to show.
  await page.evaluate(() => window.__sim.loadText('$ 1 0.000005 10.20027730826997 50 5 50 50 0.00000000005\nr 0 0 64 0 0 1000\n', 'no-board'));
  await page.waitForFunction(() => window.__sim.elementCount() === 1, null, { timeout: 10000 });
  await page.waitForTimeout(800);
  const afterSwitch = await page.evaluate(() => ({
    panels: document.querySelectorAll('[data-testid="serial-out"]').length,
    crashed: document.body.innerText.includes('Rust panic'),
  }));
  const frameErrors = consoleErrors.filter((e) => e.includes('failed'));
  check(
    'switching to a circuit without a board removes the console without crashing',
    afterSwitch.panels === 0 && !afterSwitch.crashed && frameErrors.length === 0,
    `${afterSwitch.panels} panel(s), crash overlay ${afterSwitch.crashed}, ${frameErrors.join(' | ').slice(0, 120)}`,
  );

  // ---- background grid ------------------------------------------------------
  // The grid is front-end decoration painted under the display list, so the
  // proof is an *empty* document: with nothing to replay, the canvas must
  // still show more than the flat background colour.
  await page.evaluate(() => window.__sim.loadCircuit('blank.txt'));
  await page.waitForFunction(() => window.__sim.elementCount() === 0, null, { timeout: 10000 });
  await page.evaluate(() => window.__sim.step(0));
  // Stride 1: the grid is 1px lines on a ~24px pitch, and the default
  // stride-3 lattice can miss every line when the pan phase aligns with it.
  const gridPixels = await page.evaluate(() => window.__sim.pixelSample(1));
  check(
    'the canvas paints a background grid',
    gridPixels.distinct >= 2 && gridPixels.nonBackground > 0,
    `${gridPixels.distinct} colours, ${gridPixels.nonBackground} non-background pixels on an empty document`,
  );

  // ---- demo gallery (Grid & List modes + live preview thumbnails) -----------
  await page.locator('.topbar .buttons button', { hasText: 'Demos' }).click();
  await page.waitForSelector('[data-testid="demo-browser"] .card img', { timeout: 15000 });
  const demoGrid = await page.evaluate(() => {
    const results = document.querySelector('[data-testid="demo-browser"] .results');
    const imgs = [...document.querySelectorAll('[data-testid="demo-browser"] .card img')];
    return {
      view: results?.getAttribute('data-view'),
      cards: document.querySelectorAll('[data-testid="demo-browser"] .card').length,
      rendered: imgs.filter((img) => img.src.startsWith('data:image/png') && img.naturalWidth > 0).length,
    };
  });
  check(
    'the demo gallery opens in Grid mode and renders preview thumbnails',
    demoGrid.view === 'grid' && demoGrid.cards > 300 && demoGrid.rendered > 0,
    JSON.stringify(demoGrid),
  );
  fs.mkdirSync(shotDir, { recursive: true });
  await page.screenshot({ path: path.join(shotDir, 'smoke-demo-grid.png') });

  await page.locator('[data-testid="demo-browser"] .mode-btn[data-mode="list"]').click();
  await page.waitForSelector('[data-testid="demo-browser"] .list-row img', { timeout: 10000 });
  const demoList = await page.evaluate(() => {
    const results = document.querySelector('[data-testid="demo-browser"] .results');
    const imgs = [...document.querySelectorAll('[data-testid="demo-browser"] .list-row img')];
    return {
      view: results?.getAttribute('data-view'),
      rows: document.querySelectorAll('[data-testid="demo-browser"] .list-row').length,
      rendered: imgs.filter((img) => img.src.startsWith('data:image/png') && img.naturalWidth > 0).length,
    };
  });
  check(
    'the demo gallery switches to List mode with preview thumbnails',
    demoList.view === 'list' && demoList.rows > 300 && demoList.rendered > 0,
    JSON.stringify(demoList),
  );
  await page.screenshot({ path: path.join(shotDir, 'smoke-demo-list.png') });

  await page.locator('[data-testid="demo-browser"] .cat', { hasText: 'Arduino' }).click();
  const arduinoRows = await page.locator('[data-testid="demo-browser"] .list-row').count();
  check('the demo gallery filters to the 16 Arduino demos', arduinoRows >= 16, `${arduinoRows} demos`);
  await page.locator('[data-testid="demo-browser"] [data-file="arduino-max7219-clock.txt"]').click();
  await page.waitForSelector('[data-testid="demo-browser"]', { state: 'detached', timeout: 5000 });
  await page.waitForFunction(() => window.__sim.elementCount() >= 8, null, { timeout: 10000 });
  const pickedDemo = await page.evaluate(() => window.__sim.elementCount());
  check('picking a demo from the gallery loads it', pickedDemo >= 8, `${pickedDemo} elements`);

  check('no console errors', consoleErrors.length === 0, consoleErrors.join(' | '));

  await cleanup();
}

/** Set once the browser and the static server exist; closes both, whatever happened. */
let cleanup = async () => {};

main()
  .catch(async (err) => {
    fail(err instanceof Error ? (err.stack ?? err.message) : String(err));
    await cleanup();
  })
  .finally(() => {
    // Only force the exit on failure: on success the closed browser and server let
    // node end on its own, with stdout already drained (a forced exit can truncate
    // output still queued on a pipe).
    if ((process.exitCode ?? 0) !== 0) process.exit(process.exitCode);
  });

// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
//
// Headless smoke test: serve dist/, drive the page with Playwright and check
// that a known circuit simulates. Run with `node scripts/smoke.mjs`
// (`npm run smoke` builds first). Pass `--mock` to force the mock back-end.

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const webRoot = path.resolve(here, '..');
const dist = path.join(webRoot, 'dist');
const shotDir = path.join(webRoot, 'screenshots');
const forceMock = process.argv.includes('--mock');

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
  cleanup = async () => {
    await browser.close().catch(() => {});
    server.close();
  };
  const page = await browser.newPage({ viewport: { width: 1100, height: 800 } });

  const consoleErrors = [];
  page.on('console', (msg) => {
    if (msg.type() === 'error') consoleErrors.push(msg.text());
  });
  page.on('pageerror', (err) => consoleErrors.push(`pageerror: ${err.message}`));

  const base = `http://127.0.0.1:${port}/index.html`;
  const open = async (query = '') => {
    const params = [forceMock ? 'mock=1' : '', query].filter(Boolean).join('&');
    const url = `${base}${params ? `?${params}` : ''}`;
    process.stdout.write(`opening ${url}\n`);
    await page.goto(url, { waitUntil: 'load' });
    await page.waitForFunction(() => window.__sim && window.__sim.isReady(), null, { timeout: 20000 });
    await page.waitForTimeout(400);
  };
  await open();

  const backend = await page.evaluate(() => window.__sim.backend);
  const note = await page.evaluate(() => window.__sim.note);
  process.stdout.write(`back-end: ${backend}${note ? ` (${note})` : ''}\n`);

  // The example circuits are copied out of the reference checkout by
  // scripts/sync-assets.mjs; without them `loadCircuit` reports an HTTP error.
  await page.evaluate(() => window.__sim.loadCircuit('voltdivide.txt'));
  await page.waitForFunction(() => window.__sim.sim.elementCount() > 0, null, { timeout: 10000 });
  await page.evaluate(() => window.__sim.step(120));

  const elements = await page.evaluate(() => window.__sim.sim.elementCount());
  check('example circuit loaded from /circuits', elements === 15, `${elements} elements`);

  const exampleTexts = await page.evaluate(() => window.__sim.drawnTexts());
  check('example circuit is drawn', exampleTexts.length > 0, JSON.stringify(exampleTexts));

  // A 10 V source across two 1 kΩ resistors with an analog output at the tap:
  // the tap must read 5 V. This is the fixture `crates/circuit-core`'s own
  // editor tests use, with an `O` element added so the node voltage is drawn.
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
  check('divider parsed completely', skipped === 0, `${skipped} line(s) skipped`);

  const texts = await page.evaluate(() => window.__sim.drawnTexts());
  check('node voltage is 5 V', texts.includes('5 V'), `drawn: ${JSON.stringify(texts)}`);

  const dividerCount = await page.evaluate(() => window.__sim.sim.elementCount());
  check('every divider element was built', dividerCount === 7, `${dividerCount} elements`);

  const sample = await page.evaluate(() => window.__sim.pixelSample());
  check(
    'canvas is not blank',
    sample.distinct > 1 && sample.nonBackground > 100,
    `${sample.distinct} distinct colours, ${sample.nonBackground} drawn samples`,
  );

  const info = await page.evaluate(() => window.__sim.infoLines());
  check('info panel reports the clock', info.some((l) => l.startsWith('t = ')), JSON.stringify(info));

  // Double-clicking an element must open the generated editor, and the numeric
  // shorthand the original accepts (`2k2` = 2200) must reach the core.
  const point = await page.evaluate(() => {
    const v = Array.from(window.__sim.sim.view());
    const r = document.querySelector('canvas').getBoundingClientRect();
    // The upper resistor's body centre, in circuit coordinates.
    return { x: r.left + 48 * v[0] + v[4], y: r.top + 16 * v[3] + v[5] };
  });
  await page.mouse.dblclick(point.x, point.y);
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
    'edited value changes the node voltage',
    edited.texts.some((s) => /^3\.12[45] V$/.test(s)),
    JSON.stringify(edited.texts),
  );

  // ---- oscilloscope --------------------------------------------------------
  // `capac.txt` is a 40 Hz source across an RC leg with two `o` scope lines
  // (capacitor voltage and current): small, and its trace is a real waveform
  // rather than a constant.
  await page.evaluate(() => window.__sim.loadCircuit('capac.txt'));
  await page.waitForFunction(() => window.__sim.sim.scopeCount() > 0, null, { timeout: 10000 });
  // Run long enough for several periods to land in the ring buffer. The loop is
  // bounded so a stopped simulator cannot hang the test.
  const ran = await page.evaluate(() => {
    const sim = window.__sim.sim;
    let guard = 0;
    while (sim.time() < 0.2 && guard++ < 200) window.__sim.step(200);
    return { t: sim.time(), steps: sim.steps() };
  });

  const scope = await page.evaluate(() => {
    const sim = window.__sim.sim;
    const raw = sim.scopePlotData(0, 0);
    const values = Array.from(raw);
    return {
      count: sim.scopeCount(),
      backend: window.__sim.scopeBackend(),
      info: JSON.parse(sim.scopeInfo(0)),
      canvas: window.__sim.canvasSize(),
      samples: values.length,
      distinct: new Set(values.map((v) => v.toFixed(9))).size,
      first: values.slice(0, 4).map((v) => Number(v.toFixed(4))),
      last: values.slice(-4).map((v) => Number(v.toFixed(4))),
      stats: JSON.parse(sim.scopePlotStats(0, 0)),
    };
  });
  check(
    'a circuit with an o line reports scopes',
    scope.count > 0,
    `scopeCount()=${scope.count} (${scope.backend}) at t=${ran.t.toFixed(3)}s, ${ran.steps} steps`,
  );
  check(
    'scopePlotData holds a waveform, not one repeated value',
    scope.samples > 2 && scope.distinct > 1,
    `${scope.samples} values, ${scope.distinct} distinct, first ${JSON.stringify(scope.first)}, last ${JSON.stringify(scope.last)}`,
  );
  check(
    'scopePlotStats describes the trace',
    scope.stats !== null && scope.stats.max > scope.stats.min,
    JSON.stringify(scope.stats),
  );
  check(
    'the plot was laid out and the ring covers it',
    scope.info.plotCount === 2 && scope.info.rect[2] > 0 && scope.info.rect[3] >= scope.canvas.h * 0.2,
    `rect=${JSON.stringify(scope.info.rect)} of ${JSON.stringify(scope.canvas)} plotCount=${scope.info.plotCount} speed=${scope.info.speed}`,
  );

  fs.mkdirSync(shotDir, { recursive: true });
  const scopeShot = path.join(shotDir, `smoke-scope-${backend}.png`);
  await page.screenshot({ path: scopeShot });
  process.stdout.write(`scope screenshot: ${scopeShot}\n`);

  // The strip clips its own drawing, and a `save()` left unbalanced inside that
  // clip used to keep the clip live for every later frame: the canvas froze on
  // the frame the strip first appeared while the simulator kept running, so the
  // current dots never moved and clicks landed on a picture that no longer
  // matched the view. Assert the pixels follow a view change.
  const canvasHash = () =>
    page.evaluate(() => {
      // The circuit area only: under the leaked clip the strip still repainted,
      // so hashing the whole canvas would not have caught this.
      const c = document.querySelector('canvas');
      const w = c.width;
      const h = Math.floor(c.height * 0.6);
      const d = c.getContext('2d').getImageData(0, 0, w, h).data;
      let count = 0;
      let h2 = 2166136261;
      for (let i = 0; i < d.length; i += 4) {
        if (d[i] | d[i + 1] | d[i + 2]) count++;
        h2 = Math.imul(h2 ^ (d[i] + 3 * d[i + 1] + 7 * d[i + 2]), 16777619) >>> 0;
      }
      return { h2, count };
    });
  const pixelsBefore = await canvasHash();
  await page.evaluate(() => {
    window.__sim.sim.pan(0, 96);
    window.__sim.step(0); // run + draw in this task, so no RAF timing is involved
  });
  const pixelsAfter = await canvasHash();
  check(
    'the canvas repaints when the view moves',
    pixelsBefore.h2 !== pixelsAfter.h2,
    `hash ${pixelsBefore.h2} -> ${pixelsAfter.h2}, lit ${pixelsBefore.count} -> ${pixelsAfter.count}`,
  );

  // ---- scope auto range ----------------------------------------------------
  // A signal far smaller than the scale the scope starts with (5 mV into a
  // 5 V/div scale, which is what a file carrying `capac.txt`'s `o` line asks
  // for) used to draw a flat line at the middle of the panel: the auto scale
  // only ever grew. The original halved it on every painted frame
  // (`Scope.draw`'s `reduceRange` loop) and grew it back to fit, so the trace
  // fills the panel within a few frames and keeps doing so as the signal
  // decays.
  const tinySignal = [
    '$ 1 0.000005 14.235633750745258 55 5 50',
    'v 176 256 176 80 0 1 40 0.005 0 0 0.5',
    'r 176 80 336 80 0 180',
    'c 336 80 336 256 0 0.000032999999999999996 -0.3187640177720373',
    'w 176 256 336 256 0',
    'o 2 64 0 4099 5 0.05 0 2 2 3',
  ].join('\n');
  await page.evaluate((text) => window.__sim.loadText(text, 'tiny signal'), tinySignal);
  const range = await page.evaluate(() => {
    // Thirty painted frames: the scale should reach the signal's 5 mV peak long
    // before that, whichever direction it starts from.
    for (let i = 0; i < 30; i++) window.__sim.step(200);
    const sim = window.__sim.sim;
    const info = JSON.parse(sim.scopeInfo(0));
    const rect = info.rect;
    const dpr = window.devicePixelRatio || 1;
    const canvas = document.querySelector('canvas');
    const x0 = Math.round(rect[0] * dpr);
    const y0 = Math.round(rect[1] * dpr);
    const w = Math.round(rect[2] * dpr);
    const h = Math.round(rect[3] * dpr);
    const data = canvas.getContext('2d').getImageData(x0, y0, w, h).data;
    // The plot's colour, by hue rather than exact match: a one-pixel-wide
    // stroke is antialiased, so most of its pixels are a dimmed green.
    let minY = h;
    let maxY = -1;
    let pixels = 0;
    for (let y = 0; y < h; y++) {
      for (let x = Math.floor(w / 2); x < w; x++) {
        const i = (y * w + x) * 4;
        const r0 = data[i];
        const g0 = data[i + 1];
        const b0 = data[i + 2];
        if (g0 > 90 && g0 > r0 + 50 && g0 > b0 + 50) {
          pixels++;
          if (y < minY) minY = y;
          if (y > maxY) maxY = y;
        }
      }
    }
    return {
      height: h,
      pixels,
      extent: Math.max(0, maxY - minY),
      scaleV: info.scale[0],
      maxScale: info.maxScale,
      manualScale: info.manualScale,
      plots: info.plots.length,
    };
  });
  check(
    'the scope trace fills the panel for a signal far below its scale',
    range.pixels > 20 && range.extent > range.height * 0.3,
    `trace spans ${range.extent}/${range.height}px over ${range.pixels} px of plot colour, scale=${range.scaleV}`,
  );

  // The settings wheel opens the properties panel, and its checkboxes must
  // reach the core as `Scope.FLAG_*` bits.
  const gear = await page.evaluate(() => {
    const r = document.querySelector('canvas').getBoundingClientRect();
    const rect = JSON.parse(window.__sim.sim.scopeInfo(0)).rect;
    return { x: r.left + rect[0] + 18, y: r.top + rect[1] + rect[3] - 18 };
  });
  await page.mouse.click(gear.x, gear.y);
  await page.waitForSelector('.modal', { timeout: 5000 });
  const panelTitle = await page.textContent('.modal-title');
  check('the gear opens the scope settings', /Scope Properties/.test(panelTitle ?? ''), panelTitle ?? '');
  await page.screenshot({ path: path.join(shotDir, `smoke-scope-settings-${backend}.png`) });
  const rmsRow = page.locator('.modal label.edit-row', { hasText: 'Show RMS Average' }).locator('input');
  await rmsRow.check();
  await page.click('.modal .dialog-button.primary');
  const flagged = await page.evaluate(() => JSON.parse(window.__sim.sim.scopeInfo(0)));
  check(
    'a settings checkbox reaches the core as a flag bit',
    flagged.showRms === true && (flagged.flags & 16384) !== 0,
    `flags=${flagged.flags} showRms=${flagged.showRms}`,
  );
  await page.evaluate(() => window.__sim.sim.setScopeFlag(0, 16384, false));

  const strip = await page.evaluate(() => window.__sim.scopeStripSample(1));
  check(
    'the scope region of the canvas is drawn',
    strip.distinct > 1,
    `${strip.distinct} distinct colours, ${strip.nonBackground} drawn samples`,
  );

  // The share-link checks below expect the divider document, which the scope
  // checks above replaced.
  await page.evaluate((text) => window.__sim.loadText(text, 'smoke divider'), divider);
  await page.evaluate(() => window.__sim.step(120));

  // The share link must round-trip through the same lz-string the original
  // ships, so a link made here opens there.
  const linkOk = await page.evaluate(() => {
    const link = window.__sim.exportLink();
    const ctz = new URL(link).searchParams.get('ctz');
    return { link: link.slice(0, 80), hasCtz: Boolean(ctz) && ctz.length > 10 };
  });
  check('export link carries a ?ctz= payload', linkOk.hasCtz, linkOk.link);

  // Start-up parameters, matching circuitjs1/README.md: a share link, a plain
  // `cct=` blob, and a named example circuit.
  const link = await page.evaluate(() => window.__sim.exportLink());
  await open(new URL(link).search.slice(1));
  const shared = await page.evaluate(() => window.__sim.sim.elementCount());
  check('?ctz= link loads the circuit', shared === 7, `${shared} elements`);

  await open('startCircuit=voltdivide.txt');
  const named = await page.evaluate(() => window.__sim.sim.elementCount());
  check('?startCircuit= loads an example', named === 15, `${named} elements`);

  // Percent-encoded once, exactly as a browser sends it.
  await open('cct=' + encodeURIComponent(divider));
  const fromText = await page.evaluate(() => window.__sim.sim.elementCount());
  check('?cct= loads an inline circuit', fromText === 7, `${fromText} elements`);

  // ---- push switch ----------------------------------------------------------
  // A push switch is closed only while the mouse button holds it: the original
  // remembered it on mouse-down (`heldSwitchElm`) and let it spring back on
  // mouse-up. The mock back-end has no switch interaction, so this is the
  // wasm core's behaviour reaching the page's own mouse handlers.
  if (backend !== 'wasm') {
    process.stdout.write('skip  push switch: only the wasm core models switches\n');
  } else {
    const pushSwitch = [
      '$ 1 0.000005 10.20027730826997 50 5 50 0.00000000005',
      'v 0 64 0 0 0 0 40 10 0 0 0.5',
      'g 0 64 0 80 0',
      'w 0 0 32 0 0',
      's 32 0 32 32 0 1 true',
      'r 32 32 0 32 0 1000',
      '',
    ].join('\n');
    await page.evaluate((text) => window.__sim.loadText(text, 'push switch'), pushSwitch);
    await page.evaluate(() => window.__sim.step(0));
    const pushPoint = await page.evaluate(() => {
      const sim = window.__sim.sim;
      let rect = null;
      for (let i = 0; i < sim.elementCount() && !rect; i++) {
        const info = JSON.parse(sim.elementInfo(i));
        if (info.kind === 'Switch') rect = info.switchRect;
      }
      const v = Array.from(sim.view());
      const r = document.querySelector('canvas').getBoundingClientRect();
      const cx = rect[0] + rect[2] / 2;
      const cy = rect[1] + rect[3] / 2;
      return { x: r.left + cx * v[0] + v[4], y: r.top + cy * v[3] + v[5] };
    });
    const pushState = () =>
      page.evaluate(() => window.__sim.sim.dump().match(/^s 32 0 32 32 0 (\d) true$/m)?.[1]);
    await page.mouse.move(pushPoint.x, pushPoint.y);
    await page.mouse.down();
    const whileHeld = await pushState();
    await page.mouse.up();
    const afterRelease = await pushState();
    check(
      'a push switch is closed while held and springs open on release',
      whileHeld === '0' && afterRelease === '1',
      `position while held ${whileHeld}, after release ${afterRelease} (0 = closed)`,
    );
  }

  // ---- Arduino serial console ----------------------------------------------
  // This front-end had no window into a sketch at all: a board's USART output
  // went nowhere. The examples under `assets/arduino/` are the project's own
  // (synced in beside the reference's circuits), and they are the shortest way
  // to exercise the whole path — menu entry, circuit, firmware, console.
  //
  // The mock back-end re-implements the core's API subset and has no Arduino
  // in it, so the panel has nothing to attach to there; `SerialConsole` checks
  // for the same methods and stays out of the way.
  const hasArduino = await page.evaluate(() => typeof window.__sim.sim.takeArduinoSerial === 'function');
  if (!hasArduino) {
    process.stdout.write('skip  Arduino console: this back-end has no Arduino API\n');
  } else {
    await open('startCircuit=arduino-serial-echo.txt');
    await page.waitForSelector('[data-testid="serial-out"]', { timeout: 15000 });
    const consolePanel = await page.evaluate(() => {
      const out = document.querySelector('[data-testid="serial-out"]');
      return {
        boards: document.querySelectorAll('.console-board').length,
        firmware: document.querySelector('.console-firmware')?.textContent ?? '',
        out: out?.textContent ?? '',
      };
    });
    check(
      'the example loads with a console panel for its board',
      consolePanel.boards === 1 && /\d+ bytes/.test(consolePanel.firmware),
      `${consolePanel.boards} board(s), firmware "${consolePanel.firmware}"`,
    );

    // `Serial.begin(9600)` is 16_640 cycles a frame, so the 53-character
    // greeting is ~110 timesteps of firmware and half a second here. Wait for
    // the closing newline rather than the words: the panel drains a frame at a
    // time, so the last character of a line is its own frame and arrives one
    // frame later.
    await page.waitForFunction(
      () => (document.querySelector('[data-testid="serial-out"]')?.textContent ?? '').endsWith('press Enter.\n'),
      null,
      { timeout: 20000 },
    );
    const greeting = await page.evaluate(() => document.querySelector('[data-testid="serial-out"]').textContent);
    check(
      'the console shows what the sketch printed',
      greeting === 'Hello from the circuit!\nType a line and press Enter.\n',
      JSON.stringify(greeting),
    );

    // Typing a line hands it to the sketch, which echoes it back and answers
    // the newline. This is the other half of the console: the input box.
    await page.fill('[data-testid="serial-input"]', 'ping');
    await page.press('[data-testid="serial-input"]', 'Enter');
    await page.waitForFunction(
      () => (document.querySelector('[data-testid="serial-out"]')?.textContent ?? '').endsWith('came back\n'),
      null,
      { timeout: 20000 },
    );
    const echoed = await page.evaluate(() => document.querySelector('[data-testid="serial-out"]').textContent);
    check(
      'the sketch echoes a line typed into the console',
      echoed.endsWith('ping  <- your line came back\n'),
      JSON.stringify(echoed.slice(-40)),
    );

    // ---- Raspberry Pi Pico example -------------------------------------------
    // The Pico's own example (`assets/pico/`): the board boots its packed flash
    // image, prints on UART0 (Serial1), and the console names the board and
    // offers a .uf2 upload. The board runs 4 ms of firmware a timestep; the
    // greeting follows lcd.init()'s second of waiting, some 250 steps.
    await open('startCircuit=pico-button-lcd.txt');
    await page.waitForFunction(
      () => (document.querySelector('[data-testid="serial-out"]')?.textContent ?? '').includes('ready: press the button\n'),
      null,
      { timeout: 30000 },
    ).catch(() => {});
    const pico = await page.evaluate(() => ({
      title: document.querySelector('.console-title')?.textContent ?? '',
      out: document.querySelector('[data-testid="serial-out"]')?.textContent ?? '',
      accept: document.querySelector('[data-testid="serial-upload"]')?.getAttribute('accept') ?? '',
    }));
    check(
      'the Pico example boots and prints on its console',
      pico.title.startsWith('Raspberry Pi Pico') && pico.out.includes('ready: press the button\n'),
      `${JSON.stringify(pico.title)}: ${JSON.stringify(pico.out.slice(0, 60))}`,
    );
    check('the Pico console uploads .uf2 (or .bin)', pico.accept === '.uf2,.bin', pico.accept);

    // The panel belongs to the boards in the document, so a circuit without
    // one must not keep the height it was taking.
    await open('startCircuit=555int.txt');
    await page.waitForTimeout(600);
    const withoutBoard = await page.evaluate(() => document.querySelectorAll('.console-board').length);
    check('a circuit without a board has no console', withoutBoard === 0, `${withoutBoard} board(s)`);
  }

  // ---- scope spectrum, X-Y, arrangement, measurements & Draw menu -----------
  if (backend === 'wasm') {
    // 1. Two-scope circuit: test Stack All / Unstack All and Spectrum / X-Y.
    const twoScopeAc = [
      '$ 1 0.000005 10.20027730826997 50 5 50 0.00000000005',
      'v 0 48 0 0 0 1 40 5 0 0 0.5',
      'g 0 48 0 64 0',
      'r 0 0 64 0 0 1000',
      'c 64 0 64 48 0 0.000005 0',
      'w 64 48 0 48 0',
      'o 2 64 0 4099 5 0.01 0 2 2 3',
      'o 3 64 0 4099 5 0.01 1 2 3 3',
      '',
    ].join('\n');
    await page.evaluate((text) => window.__sim.loadText(text, 'two scopes'), twoScopeAc);
    for (let k = 0; k < 4; k++) await page.evaluate(() => window.__sim.step(16));

    const clickMenu = async (menuLabel, itemLabel) => {
      await page.evaluate((ml) => {
        for (const el of document.querySelectorAll('.menu-label')) {
          if (el.textContent?.trim() === ml) {
            el.click();
            return;
          }
        }
      }, menuLabel);
      await page.evaluate((il) => {
        for (const el of document.querySelectorAll('.menu-item')) {
          if (el.textContent?.trim() === il) {
            el.click();
            return;
          }
        }
      }, itemLabel);
    };

    await clickMenu('Scopes', 'Stack All');
    await page.evaluate(() => window.__sim.step(0));
    const stacked = await page.evaluate(() => [
      JSON.parse(window.__sim.sim.scopeInfo(0)).position,
      JSON.parse(window.__sim.sim.scopeInfo(1)).position,
    ]);
    check('Scopes → Stack All puts both scopes in column 0', stacked[0] === 0 && stacked[1] === 0, JSON.stringify(stacked));

    await clickMenu('Scopes', 'Unstack All');
    await page.evaluate(() => window.__sim.step(0));
    const unstacked = await page.evaluate(() => [
      JSON.parse(window.__sim.sim.scopeInfo(0)).position,
      JSON.parse(window.__sim.sim.scopeInfo(1)).position,
    ]);
    check('Scopes → Unstack All separates scopes into columns', unstacked[0] === 0 && unstacked[1] === 1, JSON.stringify(unstacked));

    await clickMenu('Scopes', 'Combine All');
    await page.evaluate(() => window.__sim.step(0));
    const combined = await page.evaluate(() => ({
      count: window.__sim.sim.scopeCount(),
      plots: JSON.parse(window.__sim.sim.scopeInfo(0)).plotCount,
    }));
    check('Scopes → Combine All merges plots into one scope', combined.count === 1 && combined.plots === 4, JSON.stringify(combined));

    await clickMenu('Scopes', 'Separate All');
    await page.evaluate(() => window.__sim.step(0));
    const separated = await page.evaluate(() => ({
      count: window.__sim.sim.scopeCount(),
      plots: [0, 1].map((i) => JSON.parse(window.__sim.sim.scopeInfo(i)).plotCount),
    }));
    check(
      'Scopes → Separate All splits plots back into separate scopes',
      separated.count === 2 && separated.plots.join(',') === '2,2',
      JSON.stringify(separated),
    );

    // Switch scope 0 into Spectrum and X-Y and verify rendering.
    await page.evaluate(() => window.__sim.sim.setScopeDisplay(0, 'fft'));
    for (let k = 0; k < 4; k++) await page.evaluate(() => window.__sim.step(16));
    const fftState = await page.evaluate(() => {
      const info = JSON.parse(window.__sim.sim.scopeInfo(0));
      const spec = window.__sim.sim.scopeSpectrum(0, 0);
      const specInfo = JSON.parse(window.__sim.sim.scopeSpectrumInfo(0, 0));
      return { showFft: info.showFft, bins: spec.length, nyquistHz: specInfo?.nyquistHz ?? 0 };
    });
    check(
      'scope spectrum mode renders FFT data from the core',
      fftState.showFft === true && fftState.bins > 0 && fftState.nyquistHz > 0,
      JSON.stringify(fftState),
    );

    await page.evaluate(() => window.__sim.sim.setScopeDisplay(0, 'xy'));
    for (let k = 0; k < 4; k++) await page.evaluate(() => window.__sim.step(16));
    const xyState = await page.evaluate(() => {
      const info = JSON.parse(window.__sim.sim.scopeInfo(0));
      const pts = window.__sim.sim.scopeXyData(0);
      return { plotXY: info.plotXY, pairs: Math.floor(pts.length / 2) };
    });
    check(
      'scope X-Y mode accumulates and draws locus pairs',
      xyState.plotXY === true && xyState.pairs > 0,
      JSON.stringify(xyState),
    );

    // 2. Measurement panel: visible with a probe, matches core text, hides without.
    const probeDivider = [
      '$ 1 0.000005 10.20027730826997 50 5 50 0.00000000005',
      'v 0 48 0 0 0 0 40 10 0 0 0.5',
      'g 0 48 0 64 0',
      'w 0 0 48 0 0',
      'r 48 0 48 32 0 1000',
      'r 48 32 48 48 0 1000',
      'w 48 48 0 48 0',
      'p 48 32 48 48 1 0 0',
      '',
    ].join('\n');
    await page.evaluate((text) => window.__sim.loadText(text, 'probe divider'), probeDivider);
    await page.evaluate(() => window.__sim.step(16));
    const probeUi = await page.evaluate(() => {
      const panel = document.querySelector('.probes-panel');
      const val = document.querySelector('[data-testid="probe-value"]')?.textContent ?? '';
      return { visible: panel !== null && !panel.hidden, value: val };
    });
    check(
      'measurement panel displays live probe reading in sidebar',
      probeUi.visible && probeUi.value === '5 V',
      JSON.stringify(probeUi),
    );

    await page.evaluate((text) => window.__sim.loadText(text, 'no probe'), divider);
    await page.evaluate(() => window.__sim.step(0));
    const probeHidden = await page.evaluate(() => {
      const panel = document.querySelector('.probes-panel');
      return panel === null || panel.hidden;
    });
    check('measurement panel hides when no measuring element exists', probeHidden);

    // 3. Draw menu includes Microcontrollers entries and starts AddElm mode.
    await clickMenu('Draw', 'Add LCD 16x2 (I2C)');
    const drawMode = await page.evaluate(() => window.__sim.sim.mouseMode());
    check('Draw menu includes LCD 16x2 (I2C) and arms AddElm', drawMode === 'AddElm', drawMode);
    await page.evaluate(() => window.__sim.sim.setMouseMode('Select'));

    // 4. Demo gallery opens in Grid mode, renders preview thumbnails, switches to List mode, and loads a new demo.
    await page.locator('.menubar-action').click();
    await page.waitForSelector('[data-testid="demo-browser"] .demo-card img', { timeout: 15000 });
    const gridStats = await page.evaluate(() => {
      const results = document.querySelector('[data-testid="demo-browser"] .demo-results');
      const imgs = [...document.querySelectorAll('[data-testid="demo-browser"] .demo-card img')];
      return {
        view: results?.getAttribute('data-view'),
        cards: document.querySelectorAll('[data-testid="demo-browser"] .demo-card').length,
        rendered: imgs.filter((img) => img.src.startsWith('data:image/png') && img.naturalWidth > 0).length,
      };
    });
    check(
      'Demo gallery opens in Grid mode with rendered preview thumbnails',
      gridStats.view === 'grid' && gridStats.cards > 300 && gridStats.rendered > 0,
      JSON.stringify(gridStats),
    );

    await page.locator('[data-testid="demo-browser"] .demo-mode-btn[data-mode="list"]').click();
    await page.waitForSelector('[data-testid="demo-browser"] .demo-list-row img', { timeout: 10000 });
    const listStats = await page.evaluate(() => {
      const results = document.querySelector('[data-testid="demo-browser"] .demo-results');
      const imgs = [...document.querySelectorAll('[data-testid="demo-browser"] .demo-list-row img')];
      return {
        view: results?.getAttribute('data-view'),
        rows: document.querySelectorAll('[data-testid="demo-browser"] .demo-list-row').length,
        rendered: imgs.filter((img) => img.src.startsWith('data:image/png') && img.naturalWidth > 0).length,
      };
    });
    check(
      'Demo gallery switches to List mode with rendered preview thumbnails',
      listStats.view === 'list' && listStats.rows > 300 && listStats.rendered > 0,
      JSON.stringify(listStats),
    );

    // Filter to Arduino and load one of the newly added demos (SH1107 OLED).
    await page.locator('[data-testid="demo-browser"] .demo-cat', { hasText: 'Arduino' }).click();
    const arduinoCount = await page.locator('[data-testid="demo-browser"] .demo-list-row').count();
    check('Demo gallery lists all 16 Arduino demos', arduinoCount >= 16, `${arduinoCount} demos`);
    await page.locator('[data-testid="demo-browser"] [data-file="arduino-sh1107-oled.txt"]').click();
    await page.waitForSelector('[data-testid="demo-browser"]', { state: 'detached', timeout: 5000 });
    await page.waitForFunction(() => window.__sim.elementCount() >= 8, null, { timeout: 10000 });
    const sh1107Loaded = await page.evaluate(() => window.__sim.elementCount());
    check('picking a demo from the gallery loads it', sh1107Loaded >= 8, `${sh1107Loaded} elements`);
  }

  // Back to a known state for the screenshot.
  await open('startCircuit=555int.txt');

  check('no console errors', consoleErrors.length === 0, consoleErrors.join(' | '));

  fs.mkdirSync(shotDir, { recursive: true });
  const shot = path.join(shotDir, `smoke-${backend}.png`);
  await page.screenshot({ path: shot });
  process.stdout.write(`screenshot: ${shot}\n`);

  await cleanup();
}

/** Set once the browser and static server exist; closes both on normal or error exit. */
let cleanup = async () => {};

main()
  .catch(async (err) => {
    fail(err?.stack ?? String(err));
    await cleanup();
  })
  .finally(() => {
    if ((process.exitCode ?? 0) !== 0) process.exit(process.exitCode);
  });

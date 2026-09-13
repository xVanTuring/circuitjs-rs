// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Entry point.
 *
 * Parses the original's URL parameters (see `circuitjs1/README.md`), loads the
 * circuit they name, and starts the app. The `window.__sim` object it publishes
 * is the contract the headless smoke test uses.
 *
 * The other job here is survival: a Rust panic inside the wasm module leaves
 * its `Sim` permanently borrowed, so a front-end that keeps using it after an
 * error is dead. `boot()` owns the instance and rebuilds the whole app around a
 * fresh one when that happens.
 */

import { initLang, t } from './i18n';
import { compressToEncodedURIComponent, decompressFromEncodedURIComponent } from './lzstring';
import { createSim, OPTION_CANDIDATES, type SimLike } from './sim-api';
import { CircuitApp, type AppConfig, type FatalInfo, type PixelSample } from './ui';

declare global {
  interface Window {
    __sim?: Record<string, unknown>;
  }
}

/** How many times a crash may be recovered from before the app gives up. */
const MAX_RECOVERIES = 3;

let app: CircuitApp | null = null;
let recoveries = 0;
let booted = false;

function bool(q: URLSearchParams, name: string, dflt: boolean): boolean {
  const raw = q.get(name);
  if (raw === null) return dflt;
  return raw !== 'false' && raw !== '0';
}

function candidateFor(target: CircuitApp, candidates: readonly string[]): string {
  return target.opts.resolve([...candidates]) ?? candidates[0];
}

function applyOption(
  target: CircuitApp,
  q: URLSearchParams,
  param: string,
  candidates: readonly string[],
  invert = false,
): void {
  const raw = q.get(param);
  if (raw === null) return;
  const on = raw !== 'false' && raw !== '0';
  target.sim.setOption(candidateFor(target, candidates), (invert ? !on : on) ? 1 : 0);
}

/**
 * Create the backend and the app, and (on first run) load the circuit the URL
 * asks for.
 */
async function boot(forceMock: boolean, loadStartupCircuit: boolean): Promise<void> {
  const root = document.getElementById('app');
  if (!root) throw new Error('#app is missing from index.html');
  const q = new URLSearchParams(location.search);
  if (!booted) initLang(location.search);
  booted = true;

  app?.dispose();
  const backend = await createSim(forceMock);
  const cfg: AppConfig = {
    sim: backend.sim,
    backend,
    editable: bool(q, 'editable', true),
    showSidebar: !bool(q, 'hideSidebar', false),
    showMenu: !bool(q, 'hideMenu', false),
    showInfoBox: !bool(q, 'hideInfoBox', false),
    onFatal: (info) => void onFatal(info, forceMock),
  };
  app = new CircuitApp(root, cfg);
  publishHook(app, backend.kind, backend.note);

  applyOption(app, q, 'whiteBackground', OPTION_CANDIDATES.whiteBackground);
  applyOption(app, q, 'conventionalCurrent', OPTION_CANDIDATES.conventionalCurrent);
  applyOption(app, q, 'euroResistors', OPTION_CANDIDATES.euroResistors);
  applyOption(app, q, 'usResistors', OPTION_CANDIDATES.euroResistors, true);
  app.sim.setRunning(bool(q, 'running', true));

  if (!loadStartupCircuit) return;

  const ctz = q.get('ctz');
  const cct = q.get('cct');
  const startCircuit = q.get('startCircuit');
  if (ctz) {
    app.loadCompressed(ctz);
  } else if (cct) {
    app.loadCircuitText(cct.replace(/%24/g, '$'), 'shared circuit');
  } else if (startCircuit) {
    await app.loadCircuitFile(startCircuit, startCircuit);
  } else {
    // The original opens the entry marked `>` in setuplist.txt.
    const items = await app.loadSetupList();
    const dflt = items?.find((i) => i.kind === 'default');
    await app.loadCircuitFile(dflt?.file ?? 'lrc.txt', dflt?.label ?? 'LRC Circuit');
  }
}

/**
 * Rebuild everything around a fresh `Sim`.
 *
 * The crashing circuit is deliberately not restored: it is the one that killed
 * the previous instance.
 */
async function onFatal(info: FatalInfo, forceMock: boolean): Promise<void> {
  const detail = `${info.what}: ${info.message}`;
  if (recoveries >= MAX_RECOVERIES) {
    app?.setStatus(`the simulator core has crashed ${recoveries} times; reload the page (${detail})`);
    return;
  }
  recoveries++;
  try {
    await boot(forceMock, false);
    if (info.lastGoodText) app?.loadCircuitText(info.lastGoodText, info.lastGoodLabel);
    app?.setStatus(
      `the simulation core crashed (${detail}); the simulator was restarted` +
        (info.lastGoodText ? ` and ${info.lastGoodLabel || 'the previous circuit'} restored` : ''),
    );
  } catch (err) {
    app?.setStatus(`recovery failed: ${err instanceof Error ? err.message : String(err)}`);
  }
}

/**
 * The debug surface the smoke test drives.
 *
 * Deliberately tiny: it exposes the live `Sim` plus a handful of read-backs, so
 * the test asserts on what the page actually drew rather than on internals.
 */
function publishHook(target: CircuitApp, kind: string, note: string): void {
  const hook = {
    ...target.debugApi(),
    kind,
    note,
    t,
    /** A share link for the current circuit, as `Export As Link` builds it. */
    exportLink: (): string => {
      const url = new URL(location.href);
      url.search = '';
      url.searchParams.set('ctz', compressToEncodedURIComponent(target.sim.dump()));
      return url.toString();
    },
    /** Canvas read-back, used to prove the frame is not blank. */
    pixelSample: (stride = 3): PixelSample => target.samplePixels(stride),
    /** Number of times the app has been rebuilt after a core crash. */
    recoveries: () => recoveries,
    sim: target.sim as SimLike,
  };
  window.__sim = hook;
  document.body.dataset.backend = kind;
}

void boot(bool(new URLSearchParams(location.search), 'mock', false), true).catch((err: unknown) => {
  const message = err instanceof Error ? `${err.message}\n${err.stack ?? ''}` : String(err);
  const root = document.getElementById('app') ?? document.body;
  const pre = document.createElement('pre');
  pre.className = 'fatal';
  pre.textContent = `The simulator failed to start:\n${message}`;
  root.appendChild(pre);
  console.error(err);
});

// A `#ctz=` fragment is the other half of the original's share-link support.
window.addEventListener('hashchange', () => {
  const hash = location.hash.replace(/^#/, '');
  if (!hash || !app) return;
  const text = decompressFromEncodedURIComponent(hash);
  if (text != null) app.loadCircuitText(text, 'shared circuit');
});

export { t };

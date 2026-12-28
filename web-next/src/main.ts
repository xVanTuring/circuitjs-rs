// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Entry point.
 *
 * Parses the original's URL parameters, loads the circuit they name, starts the frame
 * loop and publishes the debug handle the headless smoke test drives. Anything that
 * describes *behaviour* lives in `lib/session.svelte.ts`; this file is boot order and
 * the URL.
 */

import { mount } from 'svelte';
import App from './App.svelte';
import './app.css';
import { initLangFrom, t } from './lib/i18n.svelte';
import { decompressFromEncodedURIComponent } from './lib/lzstring';
import { urlConfig } from './lib/runtime';
import { Session, type PixelSample } from './lib/session.svelte';
import { OPTION_CANDIDATES } from './lib/sim-api';

initLangFrom();

const target = document.getElementById('app');
if (target === null) throw new Error('#app is missing from index.html');

const session = new Session();
session.setEditable(urlConfig.editable);
mount(App, { target, props: { session } });

/** Set once the startup circuit has loaded (or failed to): `ready` comes earlier. */
let started = false;

const debug = {
  get kind() {
    return session.backend?.kind ?? 'loading';
  },
  get note() {
    return session.backend?.note ?? '';
  },
  get version() {
    return session.backend?.version ?? '';
  },
  get sim() {
    return session.sim;
  },
  options: () => session.optionNames(),
  isReady: () => session.ready,
  isStarted: () => started,
  loadCircuit: (file: string) => session.loadCircuitFile(file),
  loadText: (text: string, name = 'inline') => session.loadCircuitText(text, name),
  step: (ms: number) => session.step(ms),
  drawnTexts: () => session.drawnTexts(),
  infoLines: () => session.infoLines,
  title: () => session.title(),
  elementCount: () => session.elementCount(),
  elementInfo: (i: number) => session.elementInfo(i),
  status: () => session.status,
  message: (text: string) => session.message(text),
  canvasSize: () => session.viewport,
  pixelSample: (stride?: number): PixelSample => session.samplePixels(stride),
  exportLink: () => session.exportLink(),
  zoom: (factor: number) => session.zoomBy(factor),
  setOption: (name: string, v: number) => session.sim?.setOption(name, v) ?? false,
  optionValue: (name: string) => session.sim?.option(name) ?? 0,
  setMouseMode: (mode: string) => session.setMouseMode(mode),
  startAdd: (className: string) => session.startAdd(className),
};

(window as unknown as { __sim: typeof debug }).__sim = debug;
document.body.dataset.backend = session.backend?.kind ?? 'loading';

void boot();

async function boot(): Promise<void> {
  try {
    await bootSession();
  } finally {
    started = true;
  }
}

async function bootSession(): Promise<void> {
  const backend = await session.boot();
  document.body.dataset.backend = backend.kind;
  if (backend.sim === null) return;

  applyUrlOptions();
  session.setRunning(urlConfig.running);
  await loadStartupCircuit();
}

function applyUrlOptions(): void {
  if (urlConfig.whiteBackground !== undefined) {
    session.setOption(OPTION_CANDIDATES.whiteBackground, urlConfig.whiteBackground ? 1 : 0);
  }
  if (urlConfig.conventionalCurrent !== undefined) {
    session.setOption(OPTION_CANDIDATES.conventionalCurrent, urlConfig.conventionalCurrent ? 1 : 0);
  }
  if (urlConfig.euroResistors !== undefined) {
    session.setOption(OPTION_CANDIDATES.euroResistors, urlConfig.euroResistors ? 1 : 0);
  }
  // `usResistors` is the same core option, asked the other way round.
  if (urlConfig.usResistors !== undefined) {
    session.setOption(OPTION_CANDIDATES.euroResistors, urlConfig.usResistors ? 0 : 1);
  }
}

/** `?ctz=` wins over `?cct=` wins over `?startCircuit=` wins over setuplist's default. */
async function loadStartupCircuit(): Promise<void> {
  if (urlConfig.ctz !== undefined) {
    session.loadCompressed(urlConfig.ctz);
    return;
  }
  if (urlConfig.cct !== undefined) {
    session.loadCircuitText(urlConfig.cct.replace(/%24/g, '$'), t('shared circuit'));
    return;
  }
  if (urlConfig.startCircuit !== undefined) {
    await session.loadCircuitFile(urlConfig.startCircuit, urlConfig.startCircuit);
    return;
  }
  // The original opens the entry marked `>` in setuplist.txt.
  const items = await session.loadSetupList();
  const preferred = items?.find((item) => item.kind === 'default');
  await session.loadCircuitFile(preferred?.file ?? 'lrc.txt', preferred?.label ?? 'LRC Circuit');
}

// A `#ctz=` fragment is the other half of the original's share-link support.
window.addEventListener('hashchange', () => {
  const hash = location.hash.replace(/^#/, '');
  if (hash.length === 0) return;
  const text = decompressFromEncodedURIComponent(hash);
  if (text !== null) session.loadCircuitText(text, t('shared circuit'));
});

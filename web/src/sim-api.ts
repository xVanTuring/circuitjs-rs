// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The boundary between the front-end and the simulator.
 *
 * `SimLike` is the frozen `circuit-wasm` API, restated so this package compiles
 * without the generated `.d.ts` (which only exists after
 * `wasm-pack build crates/circuit-wasm --out-dir web/pkg`). It is intentionally
 * structural: if the wasm module's own types ever drift, assigning an instance
 * to `backend.sim` here is what catches it. The `scope*`/`setScope*` members are
 * additions to that surface (the oscilloscope read-out); an older `pkg/` that
 * lacks them still loads, and `probeScopes` falls back to the dump.
 *
 * `createSim` prefers the wasm build and falls back to `MockSim`. The fallback
 * is not silent — the caller gets the reason so the status bar can show it.
 */

import { MockSim } from './mock-sim';

export interface SimLike {
  load(text: string): number;
  dump(): string;
  title(): string;
  setTitle(t: string): void;
  circuitId(): string;
  setSetupList(text: string): string;
  option(name: string): number;
  setOption(name: string, v: number): boolean;
  optionNames(): string;
  run(elapsedMs: number): void;
  /** `run` for the animation loop: drops the rest of the frame after 100 ms of work. */
  runFrame(elapsedMs: number): void;
  setRunning(r: boolean): void;
  running(): boolean;
  reset(): void;
  time(): number;
  timeStep(): number;
  stopMessage(): string;
  steps(): number;
  setViewport(w: number, h: number): void;
  render(measure: (text: string, sizePx: number, bold: boolean) => number): Float64Array;
  texts(): string;
  view(): Float64Array;
  pan(dx: number, dy: number): void;
  zoom(factor: number, sx: number, sy: number): void;
  zoomToFit(): void;
  toCircuit(sx: number, sy: number): Float64Array;
  posts(): Float64Array;
  badPosts(): Float64Array;
  mouseMove(x: number, y: number): void;
  mouseDown(x: number, y: number, mods: number): void;
  mouseDrag(x: number, y: number): void;
  mouseUp(x: number, y: number): void;
  wheel(delta: number, x: number, y: number): void;
  key(k: string, mods: number): boolean;
  mouseElm(): number;
  mouseMode(): string;
  setMouseMode(mode: string): boolean;
  isEditable?(): boolean;
  setEditable?(on: boolean): void;
  startAdd(className: string): boolean;
  selectAll(): void;
  clearSelection(): void;
  deleteSelection(): void;
  copy(): void;
  cut(): void;
  paste(): void;
  duplicate(): void;
  undo(): boolean;
  redo(): boolean;
  canUndo(): boolean;
  canRedo(): boolean;
  pushUndo(): void;
  elementCount(): number;
  elementInfo(i: number): string;
  editRows(i: number): string;
  setEditValue(i: number, row: number, value: number): boolean;
  /** Write a text or textarea edit row (optional for older `pkg/` builds). */
  setEditText?(i: number, row: number, text: string): boolean;
  infoLines(): string;
  scopeCount(): number;
  scopeInfo(i: number): string;
  /**
   * Advance the scope's auto range for a frame about to be drawn, as the
   * original did inside `Scope.draw`. Optional: an older `pkg/` that lacks it
   * still loads, and the strip then only grows the scale.
   */
  scopeAdvanceScale?(i: number): void;
  scopePlotData(i: number, plot: number): Float64Array;
  scopePlotStats(i: number, plot: number): string;
  setScopeLayout(i: number, x: number, y: number, w: number, h: number): void;
  setScopeFlag(i: number, flag: number, on: boolean): void;
  setScopeSpeed(i: number, speed: number): void;
  setScopePosition(i: number, position: number): void;
  combineAllScopes?(): number;
  separateAllScopes?(): number;
  setScopeSelected(i: number, selected: boolean): void;
  scopeSelected(): number;
  /** Bins `0..spc/2` of the current window's spectrum; `scopeSpectrumInfo` has the axes. */
  scopeSpectrum?(i: number, plot: number): Float64Array;
  scopeSpectrumInfo?(i: number, plot: number): string;
  /** Interleaved x,y pairs, oldest first. */
  scopeXyData?(i: number): Float64Array;
  scopeXyInfo?(i: number): string;
  /** Raw plot indices admitted by the scope's current flags. */
  scopeVisiblePlots?(i: number): string;
  /** Switch between `'time'`, `'spectrum'`, `'xy'`, and `'xy-v-i'` (or `'2d'`). */
  setScopeDisplay?(i: number, mode: string): void;
  /** One element's live measurement JSON, or `"null"`. */
  measurementInfo?(i: number): string;
  /** A data recorder's samples as downloadable text. */
  dataRecorderText?(i: number): string;
  /**
   * The Arduino element's host API (`crates/circuit-wasm`). Optional, like the
   * scope block above: an older `pkg/` without them still loads, and the
   * serial console then has nothing to talk to and stays out of the way.
   *
   * The core captures USART0, so a sketch's console is a drain-and-feed pair —
   * `takeArduinoSerial` hands out what it printed since the last call, and
   * `arduinoSerialInput` is what the keyboard typed. `uploadArduinoHex` takes
   * Intel HEX (what the Arduino IDE produces) and returns an error message,
   * empty when the upload was accepted.
   */
  takeArduinoSerial?(index: number): string;
  arduinoFirmware?(index: number): string;
  arduinoSerialInput?(index: number, text: string): void;
  uploadArduinoHex?(index: number, hex: string): string;
  /** The ESP32-C3 board's upload: a `.bin` image, merged flash or application. */
  uploadFirmwareBin?(index: number, bytes: Uint8Array): string;
  /** Put an element in the selection, as clicking it does. */
  selectElement?(index: number, additive: boolean): void;
}

/** Modifier bits accepted by `mouseDown` and `key`. */
export const MOD_SHIFT = 1;
export const MOD_CTRL = 2;
export const MOD_ALT = 4;
export const MOD_MIDDLE = 8;

export interface Backend {
  sim: SimLike;
  /** `wasm` when the real module loaded, `mock` when we fell back. */
  kind: 'wasm' | 'mock';
  /** Human-readable reason for the fallback (empty for wasm). */
  note: string;
}

interface WasmModule {
  default?: (input?: unknown) => Promise<unknown> | unknown;
  Sim?: new () => SimLike;
  version?: () => string;
}

let cachedWasm: WasmModule | null = null;

async function loadWasmModule(pkgName = 'circuit_wasm'): Promise<WasmModule> {
  if (cachedWasm !== null) return cachedWasm;
  const url = new URL(`pkg/${pkgName}.js`, document.baseURI).href;
  // @vite-ignore keeps the specifier dynamic: a static import would fail
  // the build outright whenever `pkg/` has not been generated yet.
  const mod = (await import(/* @vite-ignore */ url)) as WasmModule;
  if (typeof mod.default === 'function') await mod.default();
  cachedWasm = mod;
  return mod;
}

/**
 * Load the simulator.
 *
 * The path is resolved against the document so it works both in `vite dev`
 * (where `pkg/` is served straight off the project root) and in a build (where
 * the `copy-wasm` plugin drops `pkg/` next to `index.html`).
 */
export async function createSim(forceMock: boolean, pkgName = 'circuit_wasm'): Promise<Backend> {
  if (!forceMock) {
    const url = new URL(`pkg/${pkgName}.js`, document.baseURI).href;
    try {
      const mod = await loadWasmModule(pkgName);
      if (typeof mod.Sim === 'function') {
        const sim = new mod.Sim();
        if (typeof sim.render === 'function' && typeof sim.load === 'function') {
          return { sim, kind: 'wasm', note: '' };
        }
      }
      throw new Error('module loaded but exposes no usable Sim');
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      return {
        sim: new MockSim() as unknown as SimLike,
        kind: 'mock',
        note: `${url} unavailable (${reason})`,
      };
    }
  }
  return {
    sim: new MockSim() as unknown as SimLike,
    kind: 'mock',
    note: '?mock=1 requested',
  };
}

/**
 * Create an isolated `Sim` instance for offscreen thumbnail rendering so preview
 * generation never mutates the active circuit.
 */
export async function createPreviewSim(pkgName = 'circuit_wasm'): Promise<SimLike | null> {
  try {
    const mod = await loadWasmModule(pkgName);
    if (typeof mod.Sim === 'function') {
      const sim = new mod.Sim();
      if (typeof sim.render === 'function' && typeof sim.load === 'function') return sim;
    }
  } catch {
    /* wasm unavailable */
  }
  return null;
}

/**
 * Name-based access to `option(name)`.
 *
 * The core owns which options exist, and `optionNames()` is the only reliable
 * way to find out: the Java original spelled them as member variables
 * (`dotsCheckItem`, `voltsCheckItem`, ...), so the wasm wrapper had to invent
 * names (it currently reports `dots`, `grid_size`, `volts_check`,
 * `power_check`, `show_values`, `conventional_current`, `euro_resistors`,
 * `euro_gates`, `white_background`, `adjust_time_step`, `max_time_step`,
 * `min_time_step`, `voltage_range`, `speed_bar`, `current_bar`, `power_bar`).
 *
 * Rather than hard-coding one guess, every control declares its candidates and
 * takes the first the core reports; matching ignores case and underscores so
 * `whiteBackground` still finds `white_background`. A control whose option is
 * missing disables itself instead of silently doing nothing.
 */
export class OptionSet {
  private names = new Map<string, string>();

  constructor(private sim: SimLike) {
    const raw = sim.optionNames();
    let list: string[] = [];
    try {
      const parsed: unknown = JSON.parse(raw);
      if (Array.isArray(parsed)) list = parsed.map((v) => String(v));
    } catch {
      // Not JSON: fall back to a whitespace/comma separated list.
    }
    if (list.length === 0) {
      list = raw
        .split(/[\s,]+/)
        .map((s) => s.replace(/["[\]]/g, ''))
        .filter((s) => s.length > 0);
    }
    for (const name of list) this.names.set(normalize(name), name);
  }

  /** The core's own spelling of `name`, or undefined when it has no such option. */
  has(name: string): boolean {
    return this.names.has(normalize(name));
  }

  /** First candidate the core knows about, or undefined. */
  resolve(candidates: readonly string[]): string | undefined {
    for (const c of candidates) {
      const found = this.names.get(normalize(c));
      if (found !== undefined) return found;
    }
    return undefined;
  }

  value(candidates: readonly string[], fallback = 0): number {
    const name = this.resolve(candidates);
    return name === undefined ? fallback : this.sim.option(name);
  }

  set(candidates: readonly string[], value: number): boolean {
    const name = this.resolve(candidates);
    if (name === undefined) return false;
    return this.sim.setOption(name, value);
  }

  /** The names this build actually offers, for diagnostics. */
  list(): string[] {
    return [...this.names.values()];
  }
}

function normalize(name: string): string {
  return name.toLowerCase().replace(/[_-]/g, '');
}

/** Candidate spellings for each control, in the wasm's own names first. */
export const OPTION_CANDIDATES = {
  speed: ['speed_bar', 'speed', 'speedBar', 'iterCount'],
  currentSpeed: ['current_bar', 'currentSpeed', 'currentBar'],
  powerBrightness: ['power_bar', 'powerBrightness', 'powerBar'],
  showCurrent: ['dots', 'showCurrent', 'dotsCheck'],
  showVoltage: ['volts_check', 'showVoltage', 'voltsCheck'],
  showPower: ['power_check', 'showPower', 'powerCheck'],
  showValues: ['show_values', 'showValues', 'values'],
  smallGrid: ['grid_size', 'smallGrid', 'grid'],
  whiteBackground: ['white_background', 'whiteBackground', 'printable'],
  conventionalCurrent: ['conventional_current', 'conventionalCurrent'],
  euroResistors: ['euro_resistors', 'euroResistors'],
  euroGates: ['euro_gates', 'euroGates'],
  crossHair: ['show_cross_hairs', 'crossHair', 'crosshairs'],
} as const;

/** A checkbox in the Options menu: an option name plus the values it toggles. */
export interface OptionToggle {
  label: string;
  candidates: readonly string[];
  /** Value written when the box is ticked (1 unless the option is not a flag). */
  on?: number;
  /** Value written when the box is cleared (0 unless the option is not a flag). */
  off?: number;
  /** True when the box should show as ticked. */
  checked?: (value: number) => boolean;
}

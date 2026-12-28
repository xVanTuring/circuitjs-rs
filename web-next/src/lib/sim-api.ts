// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The boundary between this front-end and the simulator.
 *
 * `SimLike` is the frozen `circuit-wasm` API, restated so this package compiles
 * without the generated `.d.ts` (which only exists after
 * `wasm-pack build crates/circuit-wasm --out-dir web/pkg`). It is structural on
 * purpose: if the wasm module's own types drift, assigning an instance to
 * `Backend.sim` is what catches it.
 *
 * Unlike `web/src/sim-api.ts`, there is **no mock back-end**: a hand-written mock
 * of a surface this front-end is actively extending would quietly go stale and
 * would let a smoke test pass against invented data. A missing module is reported
 * to the user instead (`Backend.kind === 'unavailable'`).
 */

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
  selectElement(index: number, additive: boolean): void;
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

  // ---- oscilloscope read-outs the chart panel uses -------------------------
  // All optional: the module is shared with the reference front-end, and an older
  // `pkg/` that predates these still loads (the chart then draws the time domain
  // and says what it cannot show).

  /** Advance the scope's auto range for the frame about to be drawn. */
  scopeAdvanceScale?(i: number): void;
  scopePlotData(i: number, plot: number): Float64Array;
  scopePlotStats(i: number, plot: number): string;
  scopeCount(): number;
  scopeInfo(i: number): string;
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
  scopeSampleInterval?(i: number): number;
  scopeTimeAt?(i: number, xPx: number): number;
  scopeGridInfo?(i: number): string;
  /** Visible plot index under a plot-local point, or -1. */
  scopePickPlot?(i: number, xPx: number, yPx: number): number;
  scopeVisiblePlots?(i: number): string;
  setScopePlotScale?(i: number, plot: number, perDiv: number): void;
  setScopePlotPosition?(i: number, plot: number, v: number): void;
  setScopePlotAc?(i: number, plot: number, on: boolean): void;
  setScopeText?(i: number, text: string): void;
  setScopeDisplay?(i: number, mode: string): void;

  // ---- measurement elements ------------------------------------------------
  /**
   * One element's live reading, or the string `"null"` for an element that does
   * not measure anything. Optional: an older `pkg/` simply has no probe panel.
   */
  measurementInfo?(i: number): string;
  /** A data recorder's samples as the text the original downloaded. */
  dataRecorderText?(i: number): string;

  // ---- firmware elements (the Arduino Uno) ---------------------------------
  /**
   * Load Intel HEX firmware into the element at `i`. Returns the error to show
   * the user, or `undefined` when the upload succeeded.
   */
  uploadArduinoHex?(i: number, hex: string): string | undefined;
  /**
   * Load a binary image into the element at `i` — for the ESP32-C3 board, the
   * whole flash (`.ino.merged.bin`) or the application alone (`.ino.bin`).
   * Returns the error to show, or `undefined` when the upload succeeded.
   */
  uploadFirmwareBin?(i: number, bytes: Uint8Array): string | undefined;
  /**
   * One line about the element's firmware — size, load address, cycles run — or
   * `undefined` when the element runs none.
   */
  arduinoFirmware?(i: number): string | undefined;
  /**
   * Drain what the sketch at `i` has printed since the last call: `""` when
   * there is nothing new, `undefined` when the element has no console.
   */
  takeArduinoSerial?(i: number): string | undefined;
  /** Feed text to the sketch at `i`, where its `Serial.read` will find it. */
  arduinoSerialInput?(i: number, text: string): boolean;
  /** The element's EEPROM as lowercase hex, or `undefined` when it has none. */
  arduinoEepromHex?(i: number): string | undefined;
}

/** Modifier bits accepted by `mouseDown` and `key`. */
export const MOD_SHIFT = 1;
export const MOD_CTRL = 2;
export const MOD_ALT = 4;
export const MOD_MIDDLE = 8;

export interface Backend {
  /** `null` when the wasm module could not be loaded; see `note`. */
  sim: SimLike | null;
  kind: 'wasm' | 'unavailable';
  /** Human-readable reason when there is no simulator, empty otherwise. */
  note: string;
  /** The module's own version string, when it reports one. */
  version: string;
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
  // @vite-ignore keeps the specifier dynamic: a static import would fail the
  // build outright whenever `pkg/` has not been generated yet.
  const mod = (await import(/* @vite-ignore */ url)) as WasmModule;
  if (typeof mod.default === 'function') await mod.default();
  cachedWasm = mod;
  return mod;
}

/**
 * Load the simulator.
 *
 * The path is resolved against the document so it works both in `vite dev` (where
 * the middleware in `vite.config.ts` answers `/pkg/` out of `web/pkg`) and in a
 * build (where the same plugin copies `web/pkg` next to `index.html`).
 */
export async function createSim(pkgName = 'circuit_wasm'): Promise<Backend> {
  const url = new URL(`pkg/${pkgName}.js`, document.baseURI).href;
  try {
    const mod = await loadWasmModule(pkgName);
    if (typeof mod.Sim === 'function') {
      const sim = new mod.Sim();
      if (typeof sim.render === 'function' && typeof sim.load === 'function') {
        return { sim, kind: 'wasm', note: '', version: typeof mod.version === 'function' ? mod.version() : '' };
      }
    }
    throw new Error('module loaded but exposes no usable Sim');
  } catch (err) {
    const reason = err instanceof Error ? err.message : String(err);
    return {
      sim: null,
      kind: 'unavailable',
      note: `${url} unavailable (${reason})`,
      version: '',
    };
  }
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
 * The core owns which options exist and `optionNames()` is the only reliable way to
 * find out. Rather than hard-coding one guess, every control declares its candidates
 * and takes the first the core reports; matching ignores case and underscores. A
 * control whose option is missing disables itself instead of silently doing nothing.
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

// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The oscilloscope strip along the bottom of the canvas.
 *
 * The core owns the acquisition (`circuit_core::scope::Scope`): the ring
 * buffers, the min/max aggregation, the AC-coupling filter. This module owns
 * the *presentation* — the column layout, the grid, the traces, the info
 * overlays and the settings wheel — which is exactly the split the original had
 * between `CirSim.setupScopes`/`Scope.draw` and `ScopePlot.timeStep`.
 *
 * The wasm binding exposes that data through `scopeCount`, `scopeInfo`,
 * `scopePlotData`, `scopePlotStats`, `scopeSpectrum`, `scopeSpectrumInfo`,
 * `scopeXyData`, `scopeXyInfo`, `setScopeLayout`, `setScopeFlag`,
 * `setScopeSpeed`, and `setScopeDisplay` (see `crates/circuit-wasm`). When
 * those are missing — the mock back-end, or a stale `pkg/` — [`probeScopes`]
 * falls back to counting the `o` lines in the dump and the strip draws its
 * frames with a "scope data unavailable" note instead of traces.
 */

import { t } from './i18n';
import { unitText } from './units';
import type { SimLike } from './sim-api';

export interface ScopeRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** One trace, as the core reports it. */
export interface ScopePlotInfo {
  units: number;
  value: number;
  color: string;
  label: string;
  acCoupled: boolean;
  manScale: number;
  manVPosition: number;
  /** Interleaved min/max pairs, oldest sample first, one pair per pixel. */
  data: Float64Array;
  stats: PlotStats | null;
}

export interface PlotStats {
  max: number;
  min: number;
  average: number;
  rms: number;
  dutyCycle: number;
}

export interface SpectrumInfo {
  bins: number;
  binHz: number;
  nyquistHz: number;
  scale: number;
  log: boolean;
}

export interface XyInfo {
  count: number;
  scaleX: number;
  scaleY: number;
  userScale: boolean;
}

export interface ScopeInfo {
  rect: [number, number, number, number];
  plotCount: number;
  speed: number;
  position: number;
  flags: number;
  /** `[V, A, W, Ω]` auto-scale per unit class, as the original's `scale[]`. */
  scale: number[];
  showMax: boolean;
  showMin: boolean;
  showFreq: boolean;
  showFft: boolean;
  showRms: boolean;
  showAverage: boolean;
  showDutyCycle: boolean;
  showScale: boolean;
  manualScale: boolean;
  plot2d: boolean;
  plotXY: boolean;
  logSpectrum: boolean;
  maxScale: boolean;
  text: string | null;
  plots: ScopePlotInfo[];
}

/** `Scope.FLAG_*`, restated for the settings dialog. */
export const FLAG = {
  SHOW_I: 1,
  SHOW_V: 2,
  /** `showMax` is the *absence* of this bit. */
  MAX_OFF: 4,
  SHOW_FREQ: 8,
  MAN_SCALE: 16,
  SHOW_MIN: 256,
  SHOW_SCALE: 512,
  SHOW_FFT: 1024,
  MAX_SCALE: 8192,
  SHOW_RMS: 16384,
  SHOW_DUTY: 32768,
  LOG_SPECTRUM: 65536,
  SHOW_AVG: 1 << 17,
} as const;

/** `UNITS_*`, in the order `scopeInfo`'s `scale` array uses. */
export const UNITS = { V: 0, A: 1, W: 2, OHMS: 3 } as const;

const UNIT_SUFFIX = ['V', 'A', 'W', '\u03a9'];

export interface ScopeAdapter {
  count(): number;
  /** `wasm` when the core answers, `fallback` when only the dump does. */
  backend: 'wasm' | 'fallback';
  /** False when the back-end cannot supply trace data (the note is drawn). */
  available(): boolean;
  /** The core's maximum timestep, in seconds; a scope sample is `speed` of them. */
  timeStep(): number;
  /** Position and timebase, read before the layout pass. */
  geometry(i: number): { position: number; speed: number } | null;
  /** Everything needed to draw one scope, read after the layout is applied. */
  info(i: number): ScopeInfo | null;
  /**
   * Let the core advance the scope's auto range for the frame about to be
   * drawn. Called after the layout pass and before `info`, which is where the
   * original's `Scope.draw` did it.
   */
  advanceScale(i: number): void;
  /** Tell the core the plot's pixel geometry; it resizes the ring buffer. */
  setLayout(i: number, x: number, y: number, w: number, h: number): void;
  setFlag(i: number, flag: number, on: boolean): void;
  setSpeed(i: number, speed: number): void;
  setDisplay(i: number, mode: string): void;
  /** Visible raw plot indices admitted by the scope's flags. */
  visiblePlots(i: number): number[];
  /** Spectrum magnitudes `0..spc/2` for one plot, or empty if unavailable. */
  spectrum(i: number, plot: number): Float64Array;
  spectrumInfo(i: number, plot: number): SpectrumInfo | null;
  /** Interleaved `(x, y)` pairs for X-Y mode, oldest first. */
  xyData(i: number): Float64Array;
  xyInfo(i: number): XyInfo | null;
  /** The index of the selected scope, or -1. */
  selected(): number;
  /** The rects of the last layout, for hit-testing the settings wheel. */
  rects(): ScopeRect[];
}

type Probe = Record<string, unknown>;

function call<T>(sim: SimLike, name: string, ...args: unknown[]): T | undefined {
  const fn = (sim as unknown as Probe)[name];
  if (typeof fn !== 'function') return undefined;
  try {
    return (fn as (...a: unknown[]) => T).apply(sim, args);
  } catch {
    return undefined;
  }
}

function safeParse(json: unknown): unknown {
  if (typeof json !== 'string') return null;
  try {
    return JSON.parse(json);
  } catch {
    return null;
  }
}

/** Wraps whatever scope surface the back-end offers, or null when it has none. */
export function probeScopes(sim: SimLike): ScopeAdapter | null {
  if (typeof (sim as unknown as Probe).scopeCount === 'function' && typeof (sim as unknown as Probe).scopePlotData === 'function') {
    const adapter = wasmAdapter(sim);
    // Nothing to draw with no scopes; the caller caches this answer, so it must
    // return null rather than an empty strip.
    return adapter.count() > 0 ? adapter : null;
  }
  const count = countScopesInDump(sim);
  if (count <= 0) return null;
  return fallbackAdapter(sim, count);
}

function wasmAdapter(sim: SimLike): ScopeAdapter {
  const lastRects: ScopeRect[] = [];
  const count = call<number>(sim, 'scopeCount') ?? 0;
  const timeStep = (): number => {
    const v = sim.option('max_time_step');
    if (Number.isFinite(v) && v > 0) return v;
    const ts = sim.timeStep();
    return Number.isFinite(ts) && ts > 0 ? ts : 5e-6;
  };
  const parse = (i: number): ScopeInfo | null => {
    const v = safeParse(call<string>(sim, 'scopeInfo', i));
    return v && typeof v === 'object' ? (v as ScopeInfo) : null;
  };
  return {
    backend: 'wasm',
    count: () => count,
    available: () => true,
    timeStep,
    geometry: (i) => {
      const info = parse(i);
      return info ? { position: number(info.position, 0), speed: number(info.speed, 1) } : null;
    },
    info: (i) => {
      const raw = parse(i);
      if (!raw) return null;
      const base = Array.isArray(raw.plots) ? raw.plots : [];
      const plots: ScopePlotInfo[] = [];
      const n = Math.max(0, Math.floor(number(raw.plotCount, 0)));
      for (let p = 0; p < n; p++) {
        const src = (base[p] ?? {}) as Partial<ScopePlotInfo>;
        const stats = safeParse(call<string>(sim, 'scopePlotStats', i, p));
        plots.push({
          units: number(src.units, 0),
          value: number(src.value, 0),
          color: typeof src.color === 'string' ? src.color : '#FF0000',
          label: typeof src.label === 'string' ? src.label : '',
          acCoupled: src.acCoupled === true,
          manScale: number(src.manScale, 1),
          manVPosition: number(src.manVPosition, 0),
          data: toPairs(call<unknown>(sim, 'scopePlotData', i, p)),
          stats: stats && typeof stats === 'object' ? (stats as PlotStats) : null,
        });
      }
      return { ...raw, plots };
    },
    advanceScale: (i) => call<void>(sim, 'scopeAdvanceScale', i),
    setLayout: (i, x, y, w, h) => {
      lastRects[i] = { x, y, w, h };
      call<void>(sim, 'setScopeLayout', i, Math.round(x), Math.round(y), Math.round(w), Math.round(h));
    },
    setFlag: (i, flag, on) => {
      call<void>(sim, 'setScopeFlag', i, flag, on);
    },
    setSpeed: (i, speed) => {
      call<void>(sim, 'setScopeSpeed', i, speed);
    },
    setDisplay: (i, mode) => {
      call<void>(sim, 'setScopeDisplay', i, mode);
    },
    visiblePlots: (i) => {
      const parsed = safeParse(call<string>(sim, 'scopeVisiblePlots', i));
      if (Array.isArray(parsed)) {
        return parsed.filter((v): v is number => typeof v === 'number' && Number.isFinite(v));
      }
      return [0];
    },
    spectrum: (i, plot) => toPairs(call<unknown>(sim, 'scopeSpectrum', i, plot)),
    spectrumInfo: (i, plot) => {
      const v = safeParse(call<string>(sim, 'scopeSpectrumInfo', i, plot));
      return v && typeof v === 'object' ? (v as SpectrumInfo) : null;
    },
    xyData: (i) => toPairs(call<unknown>(sim, 'scopeXyData', i)),
    xyInfo: (i) => {
      const v = safeParse(call<string>(sim, 'scopeXyInfo', i));
      return v && typeof v === 'object' ? (v as XyInfo) : null;
    },
    selected: () => call<number>(sim, 'scopeSelected') ?? -1,
    rects: () => lastRects,
  };
}

function fallbackAdapter(sim: SimLike, count: number): ScopeAdapter {
  const rects: ScopeRect[] = [];
  return {
    backend: 'fallback',
    count: () => count,
    available: () => false,
    timeStep: () => (sim.timeStep() > 0 ? sim.timeStep() : 5e-6),
    geometry: () => null,
    info: () => null,
    advanceScale: () => undefined,
    setLayout: (i, x, y, w, h) => {
      rects[i] = { x, y, w, h };
    },
    setFlag: () => undefined,
    setSpeed: () => undefined,
    setDisplay: () => undefined,
    visiblePlots: () => [],
    spectrum: () => new Float64Array(0),
    spectrumInfo: () => null,
    xyData: () => new Float64Array(0),
    xyInfo: () => null,
    selected: () => -1,
    rects: () => rects,
  };
}

/**
 * How many scopes the document has, read off the dump.
 *
 * The only route when the binding has no scope API: scope lines are the ones
 * whose dump type is a lower-case `o` (`CircuitElm`'s `'O'` is the analog output
 * element). Without this the strip would disappear entirely instead of telling
 * the user why it is empty.
 */
function countScopesInDump(sim: SimLike): number {
  let count = 0;
  for (const line of sim.dump().split('\n')) {
    const head = line.trimStart().split(/\s+/, 1)[0];
    if (head === 'o') count++;
  }
  return count;
}

function number(v: unknown, fallback: number): number {
  return typeof v === 'number' && Number.isFinite(v) ? v : fallback;
}

function toPairs(raw: unknown): Float64Array {
  if (raw instanceof Float64Array) return raw;
  if (Array.isArray(raw)) return Float64Array.from(raw as number[]);
  return new Float64Array(0);
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

/** `CirSim.infoWidth` — the gutter the info panel gets on the right. */
export const INFO_WIDTH = 120;
/** `CirSim.setupScopes`'s margin between columns. */
const MARGIN = 10;

export interface ScopeLayout {
  rects: ScopeRect[];
  /** The timebase each scope must end up with (a column shares its first's). */
  speeds: number[];
  /** The rect the whole strip occupied, for the info panel's x. */
  right: number;
}

/**
 * Lay the scopes out in columns, as `CirSim.setupScopes` does.
 *
 * Positions are first made contiguous (a scope can never skip a column), the
 * strip is split evenly among the scopes sharing a column, and a scope that
 * shares a column is forced onto that column's timebase — the original did the
 * same, so stacked scopes always show the same time axis.
 */
export function layoutScopes(
  positions: number[],
  speeds: number[],
  canvasW: number,
  stripH: number,
  infoWidth = INFO_WIDTH,
): ScopeLayout {
  const count = positions.length;
  const pos: number[] = [];
  let prev = -1;
  for (let i = 0; i < count; i++) {
    let p = Math.max(0, Math.floor(positions[i]));
    if (p > prev + 1) p = prev + 1;
    pos.push(p);
    prev = p;
  }
  let colct = 0;
  for (const p of pos) colct = Math.max(colct, p + 1);
  if (colct === 0) return { rects: [], speeds: [], right: 0 };

  const colCount = new Array<number>(colct).fill(0);
  for (const p of pos) colCount[p]++;
  let iw = infoWidth;
  if (colct <= 2) iw = (iw * 3) / 2;
  let w = Math.floor((canvasW - iw) / colct);
  if (w < MARGIN * 2) w = MARGIN * 2;

  const rects: ScopeRect[] = new Array(count);
  const outSpeeds: number[] = new Array(count);
  let current = -1;
  let colh = 0;
  let row = 0;
  let columnSpeed = 1;
  for (let i = 0; i < count; i++) {
    const p = pos[i];
    if (p > current) {
      current = p;
      colh = Math.floor(stripH / colCount[p]);
      row = 0;
      columnSpeed = Math.max(1, Math.floor(speeds[i]));
    }
    rects[i] = { x: p * w, y: colh * row, w: w - MARGIN, h: colh };
    outSpeeds[i] = columnSpeed;
    row++;
  }
  return { rects, speeds: outSpeeds, right: colct * w };
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

export interface ScopeStripOptions {
  /** Where the strip starts, in CSS pixels from the top of the canvas. */
  top: number;
  width: number;
  height: number;
  /** Drawn when the back-end cannot supply trace data. */
  unavailableNote?: string;
}

/** Draw the strip. Returns the right edge of the last scope, for the info panel. */
export function drawScopeStrip(
  ctx: CanvasRenderingContext2D,
  adapter: ScopeAdapter,
  options: ScopeStripOptions,
): number {
  const count = adapter.count();
  if (count <= 0) return 0;

  if (!adapter.available()) {
    // No trace data: still show the scopes exist, stacked evenly, with the note.
    const colh = options.height / count;
    const w = Math.max(40, options.width - INFO_WIDTH);
    let right = 0;
    for (let i = 0; i < count; i++) {
      const rect = { x: 0, y: i * colh, w: w - MARGIN, h: colh };
      adapter.setLayout(i, rect.x, options.top + rect.y, rect.w, rect.h);
      drawFrame(ctx, rect.x, options.top + rect.y, rect.w, rect.h);
      drawNote(ctx, rect.x + 14, options.top + rect.y + 18, options.unavailableNote);
      right = Math.max(right, rect.x + rect.w + MARGIN);
    }
    return right;
  }

  const geometries = [];
  for (let i = 0; i < count; i++) geometries.push(adapter.geometry(i));
  const layout = layoutScopes(
    geometries.map((g) => g?.position ?? 0),
    geometries.map((g) => g?.speed ?? 1),
    options.width,
    options.height,
  );

  // Apply every scope's geometry and timebase *before* reading any samples: the
  // core sizes its ring buffer in `setScopeLayout`, and a stale ring would be
  // drawn one frame with the wrong pixel-to-sample mapping. The auto range is
  // advanced in the same pass, so the scale `drawScope` reads is this frame's —
  // the original did both inside `Scope.draw`.
  for (let i = 0; i < count; i++) {
    const rect = layout.rects[i];
    const y = options.top + rect.y;
    adapter.setLayout(i, rect.x, y, rect.w, rect.h);
    if ((geometries[i]?.speed ?? layout.speeds[i]) !== layout.speeds[i]) {
      adapter.setSpeed(i, layout.speeds[i]);
    }
    adapter.advanceScale(i);
  }

  let right = 0;
  for (let i = 0; i < count; i++) {
    const rect = layout.rects[i];
    const y = options.top + rect.y;
    right = Math.max(right, rect.x + rect.w + MARGIN);
    drawScope(ctx, adapter, i, rect, y, options);
  }
  return right;
}

function drawScope(
  ctx: CanvasRenderingContext2D,
  adapter: ScopeAdapter,
  i: number,
  rect: ScopeRect,
  y: number,
  options: ScopeStripOptions,
): void {
  const info = adapter.info(i);
  if (!info) {
    drawFrame(ctx, rect.x, y, rect.w, rect.h);
    drawNote(ctx, rect.x + 14, y + 18, options.unavailableNote);
    return;
  }
  const selected = adapter.selected() === i;

  const midY = y + rect.h / 2;
  const halfH = rect.h / 2;
  const first = info.plots[0];
  const scale = plotScale(first, info);
  const stepXSeconds = adapter.timeStep() * Math.max(1, info.speed);
  // The original picks the grid step as the first ladder value covering ~20 px.
  const gridStepX = niceStep(1e-15, stepXSeconds * 20);
  const pxPerDivX = Math.max(8, Math.round(gridStepX / Math.max(1e-15, stepXSeconds)));
  const gridStepY = niceStep(1e-8, (20 * scale.gridMax) / Math.max(1, halfH));

  ctx.save();
  ctx.beginPath();
  ctx.rect(rect.x, y, rect.w, rect.h);
  ctx.clip();

  drawFrame(ctx, rect.x, y, rect.w, rect.h, selected);

  if (info.showFft) {
    drawSpectrum(ctx, adapter, i, info, rect, y);
  } else if (info.plotXY || info.plot2d) {
    drawXy(ctx, adapter, i, info, rect, y);
  } else {
    drawGrid(ctx, rect.x, y, rect.w, rect.h, midY, halfH, scale, gridStepY, pxPerDivX);
    for (const plot of info.plots) {
      drawTrace(ctx, plot, info, rect, midY, halfH);
    }
    drawAnnotations(ctx, info, rect, y, gridStepX, gridStepY, stepXSeconds);
  }

  drawSettingsWheel(ctx, rect, y);
  ctx.restore();
}

/**
 * The FFT spectrum view, matching `Scope.drawFFT` and `web-next`'s
 * `ScopeChart.paintSpectrum`.
 */
function drawSpectrum(
  ctx: CanvasRenderingContext2D,
  adapter: ScopeAdapter,
  i: number,
  info: ScopeInfo,
  rect: ScopeRect,
  y: number,
): void {
  const visible = adapter.visiblePlots(i);
  const plotIndex = visible[0] ?? 0;
  const magnitudes = adapter.spectrum(i, plotIndex);
  const header = adapter.spectrumInfo(i, plotIndex);
  const plot = info.plots[plotIndex] ?? info.plots[0];
  const color = plot?.color ?? '#ff0000';
  const log = info.logSpectrum && header !== null;

  let peak = 0;
  for (let k = 0; k < magnitudes.length; k++) {
    const v = magnitudes[k];
    if (v !== undefined && Number.isFinite(v)) peak = Math.max(peak, v);
  }

  const nyquist = header?.nyquistHz ?? 0;
  const bins = Math.max(1, magnitudes.length);
  const hzPerPx = nyquist / Math.max(1, rect.w);
  const stepHz = niceStep(1e-9, hzPerPx * 80);

  ctx.save();
  ctx.lineWidth = 1;
  ctx.setLineDash([]);
  ctx.strokeStyle = '#404040';
  ctx.beginPath();
  if (nyquist > 0) {
    for (let hz = 0; hz <= nyquist; hz += stepHz) {
      const gx = Math.round(rect.x + (hz / nyquist) * rect.w) + 0.5;
      ctx.moveTo(gx, y);
      ctx.lineTo(gx, y + rect.h);
    }
  }
  ctx.stroke();

  ctx.strokeStyle = '#808080';
  ctx.beginPath();
  ctx.moveTo(rect.x, Math.round(y + rect.h) - 0.5);
  ctx.lineTo(rect.x + rect.w, Math.round(y + rect.h) - 0.5);
  ctx.stroke();

  const scale = header?.scale ?? 0;
  const ymult = rect.h / 10;
  let peakBin = -1;
  let peakY = y + rect.h;

  if (magnitudes.length > 0) {
    ctx.strokeStyle = color;
    ctx.beginPath();
    for (let k = 0; k < bins; k++) {
      const mag = magnitudes[k];
      if (mag === undefined || !Number.isFinite(mag)) continue;
      let py: number;
      if (log) {
        const floor = scale > 0 ? scale : 1e-12;
        py = y + rect.h - (Math.log(Math.max(mag, 1e-15)) - Math.log(floor)) * ymult;
      } else {
        py = y + rect.h - (mag / Math.max(1e-12, peak)) * (rect.h - 2);
      }
      py = Math.max(y, Math.min(y + rect.h, py));
      const px = rect.x + (k / bins) * rect.w;
      if (k === 0) ctx.moveTo(px, py);
      else ctx.lineTo(px, py);
      if (k > 0 && py < peakY) {
        peakY = py;
        peakBin = k;
      }
    }
    ctx.stroke();
  }

  ctx.font = '11px ui-monospace, monospace';
  ctx.textAlign = 'left';
  ctx.textBaseline = 'top';
  if (peakBin > 0 && header !== null) {
    const hz = peakBin * header.binHz;
    const px = rect.x + (peakBin / bins) * rect.w;
    ctx.fillStyle = color;
    ctx.fillRect(Math.round(px), y, 1, rect.h);
    const peakLabel = unitText(hz, 'Hz');
    ctx.fillText(
      peakLabel,
      Math.min(rect.x + rect.w - ctx.measureText(peakLabel).width - 4, px + 4),
      Math.max(y + 16, peakY - 12),
    );
  }

  ctx.fillStyle = '#d0d0d0';
  const label = info.text ?? plot?.label ?? '';
  if (label) ctx.fillText(`${label} (${t('Spectrum')})`, rect.x + 6, y + 3);
  if (header !== null && nyquist > 0) {
    const nyqText = unitText(nyquist, 'Hz');
    ctx.fillText(nyqText, rect.x + rect.w - ctx.measureText(nyqText).width - 4, y + 3);
  }
  ctx.restore();
}

/** The X-Y (Lissajous) locus, drawn from the core's XY ring buffer. */
function drawXy(
  ctx: CanvasRenderingContext2D,
  adapter: ScopeAdapter,
  i: number,
  info: ScopeInfo,
  rect: ScopeRect,
  y: number,
): void {
  const points = adapter.xyData(i);
  const header = adapter.xyInfo(i);
  const scaleX = header?.scaleX && header.scaleX > 0 ? header.scaleX : 1;
  const scaleY = header?.scaleY && header.scaleY > 0 ? header.scaleY : 1;

  const midX = rect.x + rect.w / 2;
  const midY = y + rect.h / 2;
  const halfW = rect.w / 2;
  const halfH = rect.h / 2;

  ctx.save();
  ctx.lineWidth = 1;
  ctx.setLineDash([]);
  ctx.strokeStyle = '#404040';
  ctx.beginPath();
  for (let k = -4; k <= 4; k++) {
    if (k === 0) continue;
    const gx = Math.round(midX + (k / 4) * halfW) + 0.5;
    const gy = Math.round(midY + (k / 4) * halfH) + 0.5;
    ctx.moveTo(gx, y);
    ctx.lineTo(gx, y + rect.h);
    ctx.moveTo(rect.x, gy);
    ctx.lineTo(rect.x + rect.w, gy);
  }
  ctx.stroke();

  ctx.strokeStyle = '#808080';
  ctx.beginPath();
  ctx.moveTo(rect.x, Math.round(midY) + 0.5);
  ctx.lineTo(rect.x + rect.w, Math.round(midY) + 0.5);
  ctx.moveTo(Math.round(midX) + 0.5, y);
  ctx.lineTo(Math.round(midX) + 0.5, y + rect.h);
  ctx.stroke();

  const color = info.plots[0]?.color ?? '#ff0000';
  ctx.strokeStyle = color;
  ctx.beginPath();
  let started = false;
  for (let k = 0; k + 1 < points.length; k += 2) {
    const pxVal = points[k];
    const pyVal = points[k + 1];
    if (pxVal === undefined || pyVal === undefined) continue;
    if (!Number.isFinite(pxVal) || !Number.isFinite(pyVal)) continue;
    const px = midX + (pxVal / scaleX) * halfW;
    const py = midY - (pyVal / scaleY) * halfH;
    if (!started) {
      ctx.moveTo(px, py);
      started = true;
    } else {
      ctx.lineTo(px, py);
    }
  }
  ctx.stroke();

  ctx.fillStyle = '#d0d0d0';
  ctx.font = '11px sans-serif';
  ctx.textAlign = 'left';
  ctx.textBaseline = 'top';
  const label = info.text ?? info.plots[0]?.label ?? '';
  ctx.fillText(label ? `${label} (X-Y)` : 'X-Y', rect.x + 6, y + 3);
  ctx.restore();
}

function drawNote(ctx: CanvasRenderingContext2D, x: number, y: number, note?: string): void {
  ctx.save();
  ctx.fillStyle = '#a0a0a0';
  ctx.font = '12px sans-serif';
  ctx.textAlign = 'left';
  ctx.textBaseline = 'alphabetic';
  ctx.fillText(note ?? t('scope data unavailable'), x, y);
  ctx.restore();
}

function drawFrame(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  highlight = false,
): void {
  ctx.save();
  ctx.strokeStyle = highlight ? '#00ffff' : '#606060';
  ctx.lineWidth = 1;
  ctx.setLineDash([]);
  ctx.beginPath();
  ctx.rect(x + 0.5, y + 0.5, w, h);
  ctx.stroke();
  ctx.restore();
}

/** The first ladder value at or past `threshold`, starting from `start`. */
function niceStep(start: number, threshold: number): number {
  let s = start;
  const MULTA = [2, 2.5, 2];
  let k = 0;
  let guard = 0;
  while (s < threshold && guard++ < 512) {
    s *= MULTA[k++ % 3];
  }
  return s;
}

interface PlotScale {
  gridMax: number;
  offset: number;
}

/**
 * The vertical scale of one plot.
 *
 * Manual scaling takes the plot's own V/div. Otherwise the core's auto scale is
 * used — `scopeAdvanceScale` has already fitted it to the visible window this
 * frame — and grown in powers of two here as well until the trace fits, which
 * is what the original's `calcPlotScale` did. The doubling is what an older
 * `pkg/` without `scopeAdvanceScale` falls back on, where the scale is never
 * reduced.
 */
function plotScale(plot: ScopePlotInfo | undefined, info: ScopeInfo): PlotScale {
  if (info.manualScale && plot) {
    // `Scope.getGridMaxFromManScale`: eight divisions over the height.
    const gridMax = Math.max(4.05 * plot.manScale, 1e-12);
    return { gridMax, offset: (gridMax * plot.manVPosition) / 100 };
  }
  const units = plot?.units ?? UNITS.V;
  let gridMax = info.scale[units] ?? 0.5;
  if (!Number.isFinite(gridMax) || gridMax <= 0) gridMax = 0.5;
  let maxAbs = 0;
  if (plot) {
    for (let k = 0; k + 1 < plot.data.length; k += 2) {
      const lo = plot.data[k];
      const hi = plot.data[k + 1];
      if (Number.isFinite(lo)) maxAbs = Math.max(maxAbs, Math.abs(lo));
      if (Number.isFinite(hi)) maxAbs = Math.max(maxAbs, Math.abs(hi));
    }
  }
  if (info.maxScale) {
    gridMax = Math.max(maxAbs, gridMax);
  } else {
    let guard = 0;
    while (maxAbs > gridMax && guard++ < 200) gridMax *= 2;
  }
  return { gridMax, offset: 0 };
}

function drawGrid(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  midY: number,
  halfH: number,
  scale: PlotScale,
  gridStepY: number,
  pxPerDivX: number,
): void {
  ctx.save();
  ctx.lineWidth = 1;
  ctx.setLineDash([]);

  // Vertical (time) divisions, anchored at the right edge like the original.
  ctx.strokeStyle = '#404040';
  ctx.beginPath();
  for (let gx = w; gx >= 0; gx -= pxPerDivX) {
    ctx.moveTo(Math.round(x + gx) + 0.5, y);
    ctx.lineTo(Math.round(x + gx) + 0.5, y + h);
  }
  ctx.stroke();

  // Horizontal (value) divisions; the centre line is the brighter one.
  const pixelsPerUnit = halfH / Math.max(1e-12, scale.gridMax);
  const stepPx = gridStepY * pixelsPerUnit;
  if (stepPx > 1) {
    ctx.strokeStyle = '#404040';
    ctx.beginPath();
    for (let ll = -100; ll <= 100; ll++) {
      const yy = midY - ll * stepPx + scale.offset * pixelsPerUnit;
      if (yy < y || yy > y + h) continue;
      if (ll === 0) continue;
      ctx.moveTo(x, Math.round(yy) + 0.5);
      ctx.lineTo(x + w, Math.round(yy) + 0.5);
    }
    ctx.stroke();
    ctx.strokeStyle = '#808080';
    ctx.beginPath();
    ctx.moveTo(x, Math.round(midY) + 0.5);
    ctx.lineTo(x + w, Math.round(midY) + 0.5);
    ctx.stroke();
  }
  ctx.restore();
}

/**
 * One trace, as the envelope the ring actually holds: a min/max pair per
 * column. The band between the columns' extremes is filled as a single closed
 * polygon, so its edges read as one continuous anti-aliased line; a row of
 * separate 1px ticks — or joins from a column's bottom to the next column's
 * top — puts sawtooth spikes along the envelope instead.
 *
 * A centre-line stroke goes on top afterwards, as wide as a column: where the
 * signal is steady (min == max) the band has no height, and the stroke is
 * what keeps the trace a continuous line there. Being the average of the two
 * edges, it never pokes outside the band where the band is thick.
 */
function drawTrace(
  ctx: CanvasRenderingContext2D,
  plot: ScopePlotInfo,
  info: ScopeInfo,
  rect: ScopeRect,
  midY: number,
  halfH: number,
  ): void {
  const pairs = Math.floor(plot.data.length / 2);
  if (pairs < 1) return;
  const scale = plotScale(plot, info);
  const stepX = rect.w / pairs;
  ctx.save();
  ctx.strokeStyle = plot.color;
  ctx.fillStyle = plot.color;
  ctx.lineWidth = Math.max(1, stepX);
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  ctx.setLineDash([]);

  // Contiguous runs of finite columns; a non-finite sample ends the band.
  const xs: number[] = [];
  const tops: number[] = [];
  const bots: number[] = [];
  const flush = (): void => {
    const n = xs.length;
    if (n === 0) return;
    if (n === 1) {
      // A lone column has no band to close; a round-capped tick draws it.
      ctx.beginPath();
      ctx.moveTo(xs[0]!, tops[0]!);
      ctx.lineTo(xs[0]!, bots[0]!);
      ctx.stroke();
    } else {
      ctx.beginPath();
      ctx.moveTo(xs[0]!, tops[0]!);
      for (let i = 1; i < n; i++) ctx.lineTo(xs[i]!, tops[i]!);
      for (let i = n - 1; i >= 0; i--) ctx.lineTo(xs[i]!, bots[i]!);
      ctx.closePath();
      ctx.fill();
      ctx.beginPath();
      for (let i = 0; i < n; i++) {
        const y = ((tops[i]! + bots[i]!) / 2);
        if (i === 0) ctx.moveTo(xs[0]!, y);
        else ctx.lineTo(xs[i]!, y);
      }
      ctx.stroke();
    }
    xs.length = 0;
    tops.length = 0;
    bots.length = 0;
  };

  for (let k = 0; k < pairs; k++) {
    const lo = plot.data[k * 2];
    const hi = plot.data[k * 2 + 1];
    if (lo === undefined || hi === undefined || !Number.isFinite(lo) || !Number.isFinite(hi)) {
      flush();
      continue;
    }
    xs.push(rect.x + (k + 0.5) * stepX);
    tops.push(midY - ((hi - scale.offset) / scale.gridMax) * halfH);
    bots.push(midY - ((lo - scale.offset) / scale.gridMax) * halfH);
  }
  flush();
  ctx.restore();
}

function drawAnnotations(
  ctx: CanvasRenderingContext2D,
  info: ScopeInfo,
  rect: ScopeRect,
  y: number,
  gridStepX: number,
  gridStepY: number,
  stepXSeconds: number,
): void {
  const plot = info.plots[0];
  const suffix = UNIT_SUFFIX[plot?.units ?? UNITS.V] ?? 'V';
  ctx.save();
  ctx.font = '12px sans-serif';
  ctx.textAlign = 'left';
  ctx.textBaseline = 'alphabetic';
  ctx.fillStyle = '#d0d0d0';

  // The per-scope label: the file's custom text, else the element's own label.
  const label = info.text ?? plot?.label ?? '';
  if (label) ctx.fillText(label, rect.x + 6, y + 13);

  let textY = y + 26;
  if (info.showScale) {
    ctx.fillText(
      `H=${unitText(gridStepX, 's')}/div  ${suffix}=${unitText(gridStepY, suffix)}/div`,
      rect.x + 6,
      textY,
    );
    textY += 14;
  }

  const stats = plot?.stats ?? null;
  if (stats && info.showMax) {
    ctx.fillStyle = plot?.color ?? '#d0d0d0';
    ctx.fillText(`Max=${unitText(stats.max, suffix)}`, rect.x + 6, textY);
    textY += 14;
  }
  if (stats && info.showMin) {
    ctx.fillStyle = plot?.color ?? '#d0d0d0';
    ctx.fillText(`Min=${unitText(stats.min, suffix)}`, rect.x + 6, rect.y + rect.h - 6);
  }
  ctx.fillStyle = '#d0d0d0';
  if (stats && info.showRms) {
    ctx.fillText(`RMS=${unitText(stats.rms, suffix)}`, rect.x + 6, textY);
    textY += 14;
  }
  if (stats && info.showAverage) {
    ctx.fillText(`Avg=${unitText(stats.average, suffix)}`, rect.x + 6, textY);
    textY += 14;
  }
  if (stats && info.showDutyCycle) {
    ctx.fillText(`Duty=${(stats.dutyCycle * 100).toFixed(1)}%`, rect.x + 6, textY);
    textY += 14;
  }
  if (stats && info.showFreq && plot) {
    const freq = estimateFrequency(plot, stepXSeconds);
    if (freq > 0) {
      ctx.fillText(`f=${unitText(freq, 'Hz')}`, rect.x + 6, textY);
    }
  }
  // Paired with the `save()` at the top. Left unbalanced it keeps the scope
  // strip's clip live for every later frame, which freezes the whole canvas.
  ctx.restore();
}

/**
 * Frequency from the visible window, by counting rising crossings of the
 * mean — a cheap estimate, as the trace carries no explicit time axis here.
 * Returns 0 when there is no usable window.
 *
 * NaN columns (slots the scope has never written, which a zoom-out exposes as
 * padding) are skipped entirely: they would poison the mean.
 */
function estimateFrequency(plot: ScopePlotInfo, stepXSeconds: number): number {
  const pairs = Math.floor(plot.data.length / 2);
  if (pairs < 4 || !(stepXSeconds > 0)) return 0;
  let sum = 0;
  let seen = 0;
  const midOf = (k: number): number => (plot.data[k * 2] as number) + (plot.data[k * 2 + 1] as number);
  for (let k = 0; k < pairs; k++) {
    const m = midOf(k) / 2;
    if (!Number.isFinite(m)) continue;
    sum += m;
    seen++;
  }
  if (seen < 4) return 0;
  const mean = sum / seen;
  let crossings = 0;
  let prevAbove = false;
  for (let k = 0; k < pairs; k++) {
    const v = midOf(k) / 2;
    if (!Number.isFinite(v)) continue;
    const above = v > mean;
    if (above && !prevAbove) crossings++;
    prevAbove = above;
  }
  // One rising crossing per period, plus a partial period at the edges.
  const periods = Math.max(1, crossings - 1);
  return periods / (seen * stepXSeconds);
}

/** The settings wheel, drawn only when the scope is big enough to hit it. */
function drawSettingsWheel(ctx: CanvasRenderingContext2D, rect: ScopeRect, y: number): void {
  if (!wheelVisible(rect)) return;
  const cx = rect.x + 18;
  const cy = y + rect.h - 18;
  ctx.save();
  ctx.strokeStyle = '#808080';
  ctx.lineWidth = 2;
  ctx.beginPath();
  ctx.arc(cx, cy, 5, 0, Math.PI * 2);
  for (let k = 0; k < 8; k++) {
    const a = (k * Math.PI) / 4;
    ctx.moveTo(cx + Math.cos(a) * 5, cy + Math.sin(a) * 5);
    ctx.lineTo(cx + Math.cos(a) * 8, cy + Math.sin(a) * 8);
  }
  ctx.stroke();
  ctx.restore();
}

function wheelVisible(rect: ScopeRect): boolean {
  return rect.w > 100 && rect.h > 100;
}

/**
 * Which scope's settings wheel is under a canvas point, or -1.
 *
 * The hit box is the same 36x36 corner the original used
 * (`Scope.cursorInSettingsWheel`).
 */
export function settingsWheelAt(adapter: ScopeAdapter, x: number, y: number): number {
  const rects = adapter.rects();
  for (let i = 0; i < rects.length; i++) {
    const r = rects[i];
    if (!r || !wheelVisible(r)) continue;
    if (x >= r.x && x <= r.x + 36 && y >= r.y + r.h - 36 && y <= r.y + r.h) return i;
  }
  return -1;
}

/** Which scope's plot area is under a canvas point, or -1. */
export function scopeAt(adapter: ScopeAdapter, x: number, y: number): number {
  const rects = adapter.rects();
  for (let i = 0; i < rects.length; i++) {
    const r = rects[i];
    if (!r) continue;
    if (x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h) return i;
  }
  return -1;
}

// ---------------------------------------------------------------------------
// Settings dialog
// ---------------------------------------------------------------------------

function button(label: string, onClick: () => void, className = 'dialog-button'): HTMLButtonElement {
  const b = document.createElement('button');
  b.textContent = label;
  b.className = className;
  b.addEventListener('click', onClick);
  return b;
}

function checkbox(label: string, checked: boolean, onChange: (on: boolean) => void): HTMLLabelElement {
  const wrap = document.createElement('label');
  wrap.className = 'edit-row';
  const box = document.createElement('input');
  box.type = 'checkbox';
  box.checked = checked;
  box.addEventListener('change', () => onChange(box.checked));
  const span = document.createElement('span');
  span.textContent = label;
  wrap.append(box, span);
  return wrap;
}

/**
 * The scope settings panel, mirroring `ScopePropertiesDialog`'s control set.
 *
 * Every control writes straight through to the core, which takes effect on the
 * next frame; the panel re-reads the scope each time it opens, so it never
 * shows a stale value. The original applied on OK, but the core is the source
 * of truth here and one extra API round-trip per toggle is cheaper than a
 * second shadow copy of the flags.
 */
export function openScopeSettings(adapter: ScopeAdapter, scopeIndex: number): void {
  const info = adapter.info(scopeIndex);
  if (!info) return;
  const overlay = document.createElement('div');
  overlay.className = 'modal-overlay';
  const box = document.createElement('div');
  box.className = 'modal';
  const head = document.createElement('div');
  head.className = 'modal-title';
  head.textContent = `${t('Scope Properties')} #${scopeIndex}`;
  const body = document.createElement('div');
  body.className = 'edit-rows';

  const speedLabel = document.createElement('div');
  speedLabel.className = 'edit-note';
  const showSpeed = (): void => {
    speedLabel.textContent = `${t('Horizontal Scale')}: ${info.speed} ${t('timesteps/pixel')}`;
  };

  const section = (title: string): HTMLElement => {
    const h = document.createElement('div');
    h.className = 'modal-title';
    h.style.fontSize = '13px';
    h.textContent = t(title);
    return h;
  };

  // Vertical scale: Auto / Auto (Max Scale) / Manual.
  const vScale = document.createElement('div');
  vScale.className = 'edit-row';
  const mode = (label: string, on: boolean, apply: () => void): void => {
    const wrap = document.createElement('label');
    const radio = document.createElement('input');
    radio.type = 'radio';
    radio.name = `scope-vscale-${scopeIndex}`;
    radio.checked = on;
    radio.addEventListener('change', () => {
      if (radio.checked) apply();
    });
    const span = document.createElement('span');
    span.textContent = t(label);
    wrap.append(radio, span);
    vScale.append(wrap);
  };
  const manual = info.manualScale;
  mode('Auto', !manual && !info.maxScale, () => {
    adapter.setFlag(scopeIndex, FLAG.MAN_SCALE, false);
    adapter.setFlag(scopeIndex, FLAG.MAX_SCALE, false);
  });
  mode('Auto (Max Scale)', !manual && info.maxScale, () => {
    adapter.setFlag(scopeIndex, FLAG.MAN_SCALE, false);
    adapter.setFlag(scopeIndex, FLAG.MAX_SCALE, true);
  });
  mode('Manual', manual, () => adapter.setFlag(scopeIndex, FLAG.MAN_SCALE, true));

  // Horizontal scale: slower / faster, halving and doubling the timebase.
  const hScale = document.createElement('div');
  hScale.className = 'edit-row';
  const slower = button('\u25c0', () => {
    adapter.setSpeed(scopeIndex, Math.max(1, info.speed / 2));
    showSpeed();
  });
  const faster = button('\u25b6', () => {
    adapter.setSpeed(scopeIndex, Math.min(1024, info.speed * 2));
    showSpeed();
  });
  hScale.append(slower, faster, speedLabel);
  showSpeed();

  // Display mode: Time / Spectrum / X-Y.
  const displayRow = document.createElement('div');
  displayRow.className = 'edit-row';
  const displayMode = (label: string, on: boolean, modeName: string): void => {
    const wrap = document.createElement('label');
    const radio = document.createElement('input');
    radio.type = 'radio';
    radio.name = `scope-display-${scopeIndex}`;
    radio.checked = on;
    radio.addEventListener('change', () => {
      if (radio.checked) adapter.setDisplay(scopeIndex, modeName);
    });
    const span = document.createElement('span');
    span.textContent = t(label);
    wrap.append(radio, span);
    displayRow.append(wrap);
  };
  const isFft = info.showFft;
  const isXy = !isFft && (info.plotXY || info.plot2d);
  displayMode('Time', !isFft && !isXy, 'time');
  displayMode('Spectrum', isFft, 'fft');
  displayMode('X-Y', isXy, 'xy');

  body.append(
    section('Display'),
    displayRow,
    checkbox(t('Log Spectrum'), info.logSpectrum, (on) =>
      adapter.setFlag(scopeIndex, FLAG.LOG_SPECTRUM, on),
    ),
    section('Vertical Scale'),
    vScale,
    section('Horizontal Scale'),
    hScale,
    section('Plots'),
    checkbox('Show Voltage', info.flags & FLAG.SHOW_V ? true : false, (on) =>
      adapter.setFlag(scopeIndex, FLAG.SHOW_V, on),
    ),
    checkbox('Show Current', info.flags & FLAG.SHOW_I ? true : false, (on) =>
      adapter.setFlag(scopeIndex, FLAG.SHOW_I, on),
    ),
    section('Show Info'),
    checkbox('Show Scale', info.showScale, (on) => adapter.setFlag(scopeIndex, FLAG.SHOW_SCALE, on)),
    checkbox('Show Peak Value', info.showMax, (on) =>
      adapter.setFlag(scopeIndex, FLAG.MAX_OFF, !on),
    ),
    checkbox('Show Negative Peak Value', info.showMin, (on) =>
      adapter.setFlag(scopeIndex, FLAG.SHOW_MIN, on),
    ),
    checkbox('Show Frequency', info.showFreq, (on) =>
      adapter.setFlag(scopeIndex, FLAG.SHOW_FREQ, on),
    ),
    checkbox('Show Average', info.showAverage, (on) =>
      adapter.setFlag(scopeIndex, FLAG.SHOW_AVG, on),
    ),
    checkbox('Show RMS Average', info.showRms, (on) =>
      adapter.setFlag(scopeIndex, FLAG.SHOW_RMS, on),
    ),
    checkbox('Show Duty Cycle', info.showDutyCycle, (on) =>
      adapter.setFlag(scopeIndex, FLAG.SHOW_DUTY, on),
    ),
  );

  if (info.text) {
    const labelRow = document.createElement('div');
    labelRow.className = 'edit-note';
    labelRow.textContent = `${t('Custom Label')}: ${info.text}`;
    body.append(labelRow);
  }

  const foot = document.createElement('div');
  foot.className = 'modal-buttons';
  const close = (): void => overlay.remove();
  foot.append(button(t('Close'), close, 'dialog-button primary'));

  box.append(head, body, foot);
  overlay.appendChild(box);
  document.body.appendChild(overlay);
  overlay.addEventListener('mousedown', (e) => {
    if (e.target === overlay) close();
  });
  document.addEventListener(
    'keydown',
    (e) => {
      if (e.key === 'Escape') close();
    },
    { once: true },
  );
}

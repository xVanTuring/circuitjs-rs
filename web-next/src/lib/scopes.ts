// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Reading the core's scope read-outs, and the drawing maths that goes with them.
 *
 * Framework-free on purpose: the numbers here are the same ones the reference
 * front-end uses (`web/src/scopes.ts`), restated for a chart that has its own
 * canvas and a DOM legend. Nothing here talks to the simulator.
 */

/** Unit classes, mirroring `circuit_core::scope::UNITS_*`. */
export const UNITS = { V: 0, A: 1, W: 2, OHMS: 3 } as const;

/** Suffix drawn next to a value, indexed by unit class. */
export const UNIT_SUFFIX = ['V', 'A', 'W', 'Ω'] as const;

/** Scope flag bits, mirroring `circuit_core::scope::FLAG_*`. */
export const FLAG = {
  SHOW_I: 1,
  SHOW_V: 2,
  MAX_OFF: 4,
  SHOW_FREQ: 8,
  MAN_SCALE: 16,
  YELM: 32,
  PLOT2D: 64,
  PLOT_XY: 128,
  SHOW_MIN: 256,
  SHOW_SCALE: 512,
  SHOW_FFT: 1024,
  IVALUE: 2048,
  PLOTS: 4096,
  MAX_SCALE: 8192,
  SHOW_RMS: 16384,
  SHOW_DUTY: 32768,
  LOG_SPECTRUM: 65536,
  SHOW_AVG: 1 << 17,
} as const;

/** One plot of one scope, as `scopeInfo` describes it. */
export interface ScopePlotInfo {
  units: number;
  value: number;
  color: string;
  label: string;
  acCoupled: boolean;
  manScale: number;
  manVPosition: number;
}

/** One scope, as `scopeInfo(i)` describes it. */
export interface ScopeInfo {
  rect: [number, number, number, number];
  plotCount: number;
  speed: number;
  position: number;
  flags: number;
  scale: number[];
  manualScale: boolean;
  maxScale: boolean;
  plot2d: boolean;
  plotXY: boolean;
  showMax: boolean;
  showMin: boolean;
  showFreq: boolean;
  showRms: boolean;
  showAverage: boolean;
  showDutyCycle: boolean;
  showScale: boolean;
  showFft: boolean;
  logSpectrum: boolean;
  text: string | null;
  plots: ScopePlotInfo[];
}

/** Per-plot statistics, as `scopePlotStats(i, plot)` describes them. */
export interface ScopeStats {
  max: number;
  min: number;
  average: number;
  rms: number;
  dutyCycle: number;
  frequency: number;
}

function parse<T>(json: string): T | null {
  try {
    const parsed: unknown = JSON.parse(json);
    return parsed === null || parsed === undefined ? null : (parsed as T);
  } catch {
    return null;
  }
}

export function parseScopeInfo(json: string): ScopeInfo | null {
  const info = parse<ScopeInfo>(json);
  if (info === null || !Array.isArray(info.plots)) return null;
  return info;
}

export function parseScopeStats(json: string): ScopeStats | null {
  return parse<ScopeStats>(json);
}

/** The spectrum's axes, as `scopeSpectrumInfo(i, plot)` describes them. */
export interface SpectrumInfo {
  count: number;
  binHz: number;
  nyquistHz: number;
  units: number;
  /** The scope's per-unit scale, which is what the log view is referenced to. */
  scale: number;
}

/** The X-Y view's extent, as `scopeXyInfo(i)` describes it. */
export interface XyInfo {
  count: number;
  scaleX: number;
  scaleY: number;
  manual: boolean;
}

export function parseSpectrumInfo(json: string): SpectrumInfo | null {
  return parse<SpectrumInfo>(json);
}

export function parseXyInfo(json: string): XyInfo | null {
  return parse<XyInfo>(json);
}

/** The vertical scale of one plot: how many units one half-height is. */
export interface PlotScale {
  gridMax: number;
  offset: number;
}

/**
 * The original's `niceStep`: multiply by 2, 2.5, 2 … until the step is coarse
 * enough to be worth drawing.
 */
export function niceStep(start: number, threshold: number): number {
  const multa = [2, 2.5, 2];
  let step = start;
  let k = 0;
  let guard = 0;
  while (step < threshold && guard++ < 512) {
    step *= multa[k++ % 3] ?? 2;
  }
  return step;
}

/**
 * One plot's vertical scale, in the three cases the original had.
 *
 * Manual: eight divisions over the height, offset by the plot's own vertical
 * position. Auto with `maxScale`: the stored scale grows to cover the window's
 * peak instead of being reduced. Auto otherwise: the core's scale, which
 * `scopeAdvanceScale` has already fitted to the visible window this frame, grown
 * here as well until the trace fits.
 */
export function plotScale(info: ScopeInfo, plot: ScopePlotInfo | undefined, data: Float64Array): PlotScale {
  if (info.manualScale && plot !== undefined) {
    const gridMax = Math.max(4.05 * plot.manScale, 1e-12);
    return { gridMax, offset: (gridMax * plot.manVPosition) / 100 };
  }
  const units = plot?.units ?? UNITS.V;
  let gridMax = info.scale[units] ?? 0.5;
  if (!Number.isFinite(gridMax) || gridMax <= 0) gridMax = 0.5;

  let maxAbs = 0;
  for (let i = 0; i < data.length; i++) {
    const v = data[i];
    if (Number.isFinite(v)) maxAbs = Math.max(maxAbs, Math.abs(v));
  }
  if (info.maxScale) {
    gridMax = Math.max(maxAbs, gridMax);
  } else {
    let guard = 0;
    while (maxAbs > gridMax && guard++ < 200) gridMax *= 2;
  }
  return { gridMax, offset: 0 };
}

/** A value in circuit units as a y pixel, given the plot's mid-line and half height. */
export function valueToY(value: number, scale: PlotScale, midY: number, halfH: number): number {
  return midY - ((value - scale.offset) / scale.gridMax) * halfH;
}

/** `1.234 V`, `-12.3 mA` — a value with its unit, in the plot's own unit class.
 *
 * A non-negative reading carries a figure space (U+2007) in the slot the minus
 * sign would occupy: unlike a plain space it is not collapsed in HTML, and in
 * the read-out's monospace font it is exactly one digit wide, so the digits
 * never slide sideways — and the entries after them never reflow — when a
 * trace crosses zero.
 */
export function formatValue(value: number, units: number): string {
  const sign = value < 0 ? '' : '\u2007';
  const suffix = UNIT_SUFFIX[units] ?? '';
  if (Math.abs(value) !== 0 && Math.abs(value) < 1e-3)
    return `${sign}${(value * 1e6).toFixed(1)} µ${suffix}`;
  if (Math.abs(value) !== 0 && Math.abs(value) < 1)
    return `${sign}${(value * 1e3).toFixed(1)} m${suffix}`;
  if (Math.abs(value) >= 1e6) return `${sign}${(value / 1e6).toFixed(2)} M${suffix}`;
  if (Math.abs(value) >= 1e3) return `${sign}${(value / 1e3).toFixed(2)} k${suffix}`;
  return `${sign}${value.toFixed(3)} ${suffix}`;
}

/** A time in seconds, in the units the read-out uses. */
export function formatTime(seconds: number): string {
  const abs = Math.abs(seconds);
  if (abs < 1e-3) return `${(seconds * 1e6).toFixed(1)} µs`;
  if (abs < 1) return `${(seconds * 1e3).toFixed(2)} ms`;
  return `${seconds.toFixed(3)} s`;
}

/** A frequency in Hz, in the units a spectrum axis uses. */
export function formatHz(hz: number): string {
  const abs = Math.abs(hz);
  if (abs >= 1e6) return `${(hz / 1e6).toFixed(2)} MHz`;
  if (abs >= 1e3) return `${(hz / 1e3).toFixed(2)} kHz`;
  if (abs >= 1) return `${hz.toFixed(1)} Hz`;
  return `${hz.toFixed(2)} Hz`;
}

/**
 * Which quantity a plot is showing, as `circuit_core::scope::VAL_*` spells it.
 *
 * Two plots of one element carry the same label (the element's own scope text), so
 * the legend needs this to tell its voltage from its current.
 */
export function quantityLabel(value: number): string {
  switch (value) {
    case 1:
      return 'Ib';
    case 2:
      return 'Ic';
    case 3:
      return 'I';
    case 4:
      return 'Vbe';
    case 5:
      return 'Vbc';
    case 6:
      return 'Vce';
    case 7:
      return 'P';
    default:
      return 'V';
  }
}

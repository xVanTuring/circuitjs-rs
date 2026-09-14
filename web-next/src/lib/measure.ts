// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Readings from the measurement elements.
 *
 * A probe, a test point, an ammeter, a data recorder or a stop trigger knows what
 * it is measuring; the core reports that as one structure per element rather than
 * making every consumer re-derive it from the element kind.
 */

/** One line of a read-out: a named number with its unit. */
export interface MeasurementRow {
  name: string;
  value: number;
  unit: string;
  /** The value as the core would print it, when it has an opinion. */
  text?: string;
}

/** One measuring element. `rows[0]` is the headline value. */
export interface Measurement {
  elm: number;
  kind: string;
  label: string;
  x: number;
  y: number;
  bbox: [number, number, number, number];
  rows: MeasurementRow[];
}

export function parseMeasurement(json: string): Measurement | null {
  try {
    const parsed: unknown = JSON.parse(json);
    if (parsed === null || parsed === undefined) return null;
    const value = parsed as Measurement;
    return Array.isArray(value.rows) ? value : null;
  } catch {
    return null;
  }
}

/** The headline reading of a measurement: its first row. */
export function headline(measurement: Measurement): MeasurementRow | undefined {
  return measurement.rows[0];
}

/** `data-20260914-1830.circuitjs.txt`, the name the original downloads. */
export function recorderFileName(now: Date = new Date()): string {
  const pad = (n: number): string => String(n).padStart(2, '0');
  const stamp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}`;
  return `data-${stamp}.circuitjs.txt`;
}

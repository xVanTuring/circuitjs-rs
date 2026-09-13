// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Number and unit handling on the browser side.
 *
 * Only two things are needed here, and neither is a reimplementation of the
 * core's `units` module:
 *
 * * [`parseUnits`] — reading a value the user typed into an edit dialog. The
 *   core deliberately takes a plain `f64` from `setEditValue`, so the
 *   shorthand (`2k2`, `4meg`, `1u`, `10n`, `3p`) has to be expanded here. The
 *   rules are the same as `circuit_core::units::parse_units`, including the
 *   ignored `rms` suffix.
 * * [`unitText`] — formatting values the front-end displays on its own (scope
 *   axes, the edit dialog's hint), matching `CircuitElm.getUnitText` so the two
 *   agree.
 */

const MU = '\u03bc';
export const OHM = '\u03a9';

/** `"####.###"`, trailing zeros dropped — `units::show_format`. */
export function fmt(v: number, frac = 3): string {
  if (Number.isNaN(v)) return 'NaN';
  if (!Number.isFinite(v)) return v > 0 ? '\u221e' : '-\u221e';
  const s = v.toFixed(frac);
  return s.includes('.') ? s.replace(/0+$/, '').replace(/\.$/, '') : s;
}

/** `units::get_unit_text`. */
export function unitText(v: number, u: string): string {
  const a = Math.abs(v);
  if (a < 1e-14) return `0 ${u}`;
  if (a < 1e-9) return `${fmt(v * 1e12)} p${u}`;
  if (a < 1e-6) return `${fmt(v * 1e9)} n${u}`;
  if (a < 1e-3) return `${fmt(v * 1e6)} ${MU}${u}`;
  if (a < 1) return `${fmt(v * 1e3)} m${u}`;
  if (a < 1e3) return `${fmt(v)} ${u}`;
  if (a < 1e6) return `${fmt(v * 1e-3)} k${u}`;
  if (a < 1e9) return `${fmt(v * 1e6)} M${u}`;
  return `${fmt(v * 1e-9)} G${u}`;
}

const SI: [string, number][] = [
  ['meg', 1e6],
  ['k', 1e3],
  ['m', 1e-3],
  ['u', 1e-6],
  ['n', 1e-9],
  ['p', 1e-12],
  ['g', 1e9],
  ['t', 1e12],
];

/**
 * Parse an edit-dialog entry: `2k2` = 2200, `4meg` = 4e6, `1u` = 1e-6.
 *
 * Returns `null` for anything that is not a number, which the caller must treat
 * as "leave the old value alone" rather than as zero.
 */
export function parseUnits(text: string): number | null {
  let t = text.trim();
  if (t === '') return null;
  if (t.toLowerCase().endsWith('rms')) t = t.slice(0, -3).trim();
  if (/^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i.test(t)) {
    const v = Number(t);
    return Number.isFinite(v) ? v : null;
  }
  const m = /^([+-]?(?:\d+\.?\d*|\.\d+))([a-zA-Z\u03bc]*)(.*)$/.exec(t);
  if (!m) return null;
  const head = Number(m[1]);
  const suffix = m[2].toLowerCase();
  const tail = m[3].trim();
  let mult = 1;
  for (const [name, scale] of SI) {
    if (suffix.startsWith(name)) {
      mult = scale;
      break;
    }
  }
  if (mult === 1 && suffix !== '') return null;
  if (tail === '') return head * mult;
  const digits = Number(tail);
  if (!Number.isFinite(digits)) return null;
  // `2k2` => 2 * 1000 + 2 * (1000 / 10^1)
  return head * mult + digits * (mult / Math.pow(10, tail.length));
}

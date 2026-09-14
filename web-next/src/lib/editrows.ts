// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The core's `editRows(i)` payload, and the shorthand a user may type into a row.
 *
 * The editor is generated from the core's own row list, so adding an editable
 * property to an element in Rust needs nothing here. The original's `new_dialog`
 * flag is not part of the payload, so the dialog re-reads the rows after every
 * write — the old front-end did the same, unconditionally.
 */

/** One row of `editRows(i)`, as `crates/circuit-wasm/src/json.rs` writes it. */
export interface EditRow {
  /** The row's label, already localised by the core. */
  name: string;
  value: number;
  widget: 'text' | 'checkbox' | 'choice' | 'button' | 'textarea';
  choices?: string[];
  selected?: number;
  /** A textarea's contents, a button's label, or a text row's prefilled string. */
  text?: string;
  dimensionless?: boolean;
  /** Checkbox rows repeat the flag in `value`, for front-ends that prefer it. */
  checked?: boolean;
}

/** `[]` for an out-of-range element and for a payload that will not parse. */
export function parseEditRows(json: string): EditRow[] {
  try {
    const parsed: unknown = JSON.parse(json);
    return Array.isArray(parsed) ? (parsed as EditRow[]) : [];
  } catch {
    return [];
  }
}

/** A plain number, including the exponent form the core itself accepts. */
const PLAIN = /^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i;

/** A leading value, then the unit letters, then the `2k2` tail. */
const SHORTHAND = /^([+-]?(?:\d+\.?\d*|\.\d+))([a-zA-Z\u00b5\u03bc]*)(.*)$/;

/** `R` where the decimal point belongs, as resistors are marked: `4R7`, `R47`, `47R`. */
const OHMS = /^([+-]?)(\d*)[rR](\d*)$/;

/**
 * Multipliers, matched case sensitively as the original's `parseUnits` did:
 * `1M` is a megaohm, `1m` a milliohm. (`units.ts` holds the core's own parser,
 * which lower-cases the prefix and knows no `R` form; the editor follows the
 * Java dialog instead.)
 */
const PREFIX: Record<string, number> = {
  f: 1e-15,
  F: 1e-15,
  p: 1e-12,
  P: 1e-12,
  n: 1e-9,
  N: 1e-9,
  u: 1e-6,
  U: 1e-6,
  '\u00b5': 1e-6,
  '\u03bc': 1e-6,
  m: 1e-3,
  k: 1e3,
  K: 1e3,
  M: 1e6,
  g: 1e9,
  G: 1e9,
  t: 1e12,
  T: 1e12,
};

/**
 * Parse an edit row's text: `2k2` = 2200, `4meg` = 4e6, `1u` = 1e-6, `4R7` = 4.7.
 *
 * Returns `null` for anything that is not a number; the dialog treats that as
 * "leave the old value alone" and marks the box, rather than as zero.
 */
export function parseUnits(text: string): number | null {
  let t = text.trim();
  if (t.toLowerCase().endsWith('rms')) t = t.slice(0, -3).trim();
  if (t === '') return null;
  if (PLAIN.test(t)) {
    const v = Number(t);
    return Number.isFinite(v) ? v : null;
  }
  const ohms = OHMS.exec(t);
  if (ohms !== null && (ohms[2] !== '' || ohms[3] !== '')) {
    const v = Number(`${ohms[1]}${ohms[2] === '' ? '0' : ohms[2]}.${ohms[3] === '' ? '0' : ohms[3]}`);
    return Number.isFinite(v) ? v : null;
  }
  const m = SHORTHAND.exec(t);
  if (m === null) return null;
  const head = Number(m[1]);
  const mult = m[2] === '' ? 1 : prefixOf(m[2]);
  if (mult === null) return null;
  const tail = m[3].trim();
  if (tail === '') return head * mult;
  const digits = Number(tail);
  if (!Number.isFinite(digits)) return null;
  // `2k2` => 2 * 1000 + 2 * (1000 / 10^1)
  return head * mult + digits * (mult / Math.pow(10, tail.length));
}

/** `meg` in any case, or one of the single-letter prefixes. */
function prefixOf(suffix: string): number | null {
  if (suffix.length > 1 && suffix.toLowerCase().startsWith('meg')) return 1e6;
  return PREFIX[suffix] ?? null;
}

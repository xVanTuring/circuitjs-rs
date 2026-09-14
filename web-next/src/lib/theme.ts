// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The two colours the circuit canvas is cleared with.
 *
 * They are literals rather than CSS custom properties because the canvas needs a
 * concrete `fillStyle`; the rest of the theme lives in `app.css`. Near-black keeps
 * the element colours the core emits (chosen for the original's black background)
 * readable while still letting the schematic sit into the dark chrome.
 */

/** Circuit background with the dark theme (the core's `white_background` off). */
export const CIRCUIT_BG = '#05080c';

/** Circuit background with `white_background` on. */
export const CIRCUIT_BG_WHITE = '#ffffff';

/** Chrome colours reused by the canvas overlays. */
export const OVERLAY = {
  selection: '#58a6ff',
  marquee: 'rgba(88, 166, 255, 0.14)',
  marqueeEdge: '#58a6ff',
} as const;
